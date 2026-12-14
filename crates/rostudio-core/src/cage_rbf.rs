//! Polyharmonic radial-basis cage deformation for layered clothing.
//!
//! Interpolates cage displacements using the linear radial kernel `phi(r) = r`
//! augmented with a first-degree polynomial `[Phi, P; P^T, 0]` so affine
//! motions are reproduced exactly. Coincident cage vertices are welded to the
//! last vertex index at each quantized position, and only cage centres near
//! the target mesh participate in the linear solve.

use std::collections::HashMap;

use glam::{DVec3, Vec3};

/// Number of nearest welded cage centres retained per mesh vertex.
pub const NEAREST: usize = 6;

/// Panel width for blocked right-looking LU factorization.
const PANEL_WIDTH: usize = 32;

/// Minimum acceptable pivot magnitude before treating a system as singular.
const SINGULAR_TOL: f64 = 1e-12;

pub struct Rbf {
    /// Source cage vertex index corresponding to each active centre.
    pub centre_vertex: Vec<usize>,
    centres: Vec<Vec3>,
    /// Flat row-major weight table of length `points.len() * centres.len()`.
    weights: Vec<f32>,
}

/// Quantizes a 3D coordinate onto a 1e-5 stud grid for vertex welding.
#[inline]
fn quantize_pos(p: Vec3) -> (i64, i64, i64) {
    (
        (p.x as f64 * 1e5).round() as i64,
        (p.y as f64 * 1e5).round() as i64,
        (p.z as f64 * 1e5).round() as i64,
    )
}

/// Welds coincident cage vertices, retaining the last vertex index at each
/// distinct quantized position.
pub fn weld(cage: &[Vec3]) -> Vec<(Vec3, usize)> {
    let mut by_key: HashMap<(i64, i64, i64), usize> = HashMap::with_capacity(cage.len());
    let mut unique: Vec<(Vec3, usize)> = Vec::with_capacity(cage.len());
    for (v_idx, &pos) in cage.iter().enumerate() {
        let key = quantize_pos(pos);
        match by_key.get(&key) {
            Some(&slot) => unique[slot].1 = v_idx,
            None => {
                by_key.insert(key, unique.len());
                unique.push((pos, v_idx));
            }
        }
    }
    unique
}

fn nearest_k(candidates: &[(Vec3, usize)], target: Vec3, k: usize, buf: &mut Vec<(f32, usize)>) {
    buf.clear();
    for (idx, &(pos, _)) in candidates.iter().enumerate() {
        let d2 = pos.distance_squared(target);
        if buf.len() < k || d2 < buf[buf.len() - 1].0 {
            let pos_at = buf.partition_point(|e| e.0 <= d2);
            buf.insert(pos_at, (d2, idx));
            if buf.len() > k {
                buf.pop();
            }
        }
    }
}

fn gather_active_centres(welded: &[(Vec3, usize)], probes: &[Vec3]) -> Vec<usize> {
    let mut marked = vec![false; welded.len()];
    let mut scratch = Vec::with_capacity(NEAREST + 1);
    for &p in probes {
        nearest_k(welded, p, NEAREST, &mut scratch);
        for &(_, idx) in &scratch {
            marked[idx] = true;
        }
    }
    marked
        .into_iter()
        .enumerate()
        .filter_map(|(i, keep)| keep.then_some(i))
        .collect()
}

/// Builds the symmetric `(n + 4) x (n + 4)` saddle-point matrix `[Phi, P; P^T, 0]`.
fn build_saddle_matrix(centres: &[Vec3]) -> Vec<f64> {
    let n = centres.len();
    let dim = n + 4;
    let mut mat = vec![0.0f64; dim * dim];
    for i in 0..n {
        let pi = centres[i];
        let base_i = i * dim;
        for j in (i + 1)..n {
            let r = pi.distance(centres[j]) as f64;
            mat[base_i + j] = r;
            mat[j * dim + i] = r;
        }
        let p_row = [1.0, pi.x as f64, pi.y as f64, pi.z as f64];
        for (k, val) in p_row.into_iter().enumerate() {
            mat[base_i + n + k] = val;
            mat[(n + k) * dim + i] = val;
        }
    }
    mat
}

#[inline]
fn exchange_rows(data: &mut [f64], stride: usize, a: usize, b: usize) {
    if a == b {
        return;
    }
    let (r_lo, r_hi) = if a < b { (a, b) } else { (b, a) };
    let (upper, lower) = data.split_at_mut(r_hi * stride);
    upper[r_lo * stride..(r_lo + 1) * stride].swap_with_slice(&mut lower[..stride]);
}

/// In-place blocked right-looking LU factorization with partial pivoting.
///
/// Overwrites `mat` with `U` on/above the diagonal and unit-diagonal `L`
/// multipliers strictly below the diagonal. Returns pivot row indices on
/// success, or `None` if a near-zero or non-finite pivot is encountered.
fn lu_decompose_blocked(mat: &mut [f64], n: usize) -> Option<Vec<usize>> {
    let mut piv_table = vec![0usize; n];
    let mut panel_start = 0usize;

    while panel_start < n {
        let panel_end = (panel_start + PANEL_WIDTH).min(n);

        // Step 1: Unblocked panel factorization across columns `panel_start..panel_end`.
        for col in panel_start..panel_end {
            let mut best_row = col;
            let mut best_mag = mat[col * n + col].abs();
            for row in (col + 1)..n {
                let mag = mat[row * n + col].abs();
                if mag > best_mag {
                    best_mag = mag;
                    best_row = row;
                }
            }
            if !best_mag.is_finite() || best_mag < SINGULAR_TOL {
                return None;
            }
            piv_table[col] = best_row;
            if best_row != col {
                exchange_rows(mat, n, col, best_row);
            }

            let recip = 1.0 / mat[col * n + col];
            let (head, tail) = mat.split_at_mut((col + 1) * n);
            let pivot_slice = &head[col * n..col * n + panel_end];
            for row_slice in tail.chunks_exact_mut(n) {
                let factor = row_slice[col] * recip;
                row_slice[col] = factor;
                if factor != 0.0 {
                    for j in (col + 1)..panel_end {
                        row_slice[j] -= factor * pivot_slice[j];
                    }
                }
            }
        }

        if panel_end < n {
            let trail_cols = n - panel_end;

            // Step 2: Solve `L_11 * U_12 = A_12` for the upper-right strip.
            for r in (panel_start + 1)..panel_end {
                let (prior_rows, rest) = mat.split_at_mut(r * n);
                let (l_vals, right_part) = rest.split_at_mut(panel_end);
                let u_dst = &mut right_part[..trail_cols];
                for k in panel_start..r {
                    let l_rk = l_vals[k];
                    if l_rk != 0.0 {
                        let u_src = &prior_rows[k * n + panel_end..k * n + n];
                        for (d, &s) in u_dst.iter_mut().zip(u_src) {
                            *d -= l_rk * s;
                        }
                    }
                }
            }

            // Step 3: Trailing Schur complement update `A_22 -= L_21 * U_12` (row-major ikj).
            let (top_half, bot_half) = mat.split_at_mut(panel_end * n);
            for row_slice in bot_half.chunks_exact_mut(n) {
                let (l_strip, a22_row) = row_slice.split_at_mut(panel_end);
                for k in panel_start..panel_end {
                    let l_ik = l_strip[k];
                    if l_ik != 0.0 {
                        let u_row = &top_half[k * n + panel_end..k * n + n];
                        for (dst, &u_kj) in a22_row.iter_mut().zip(u_row) {
                            *dst -= l_ik * u_kj;
                        }
                    }
                }
            }
        }

        panel_start = panel_end;
    }

    Some(piv_table)
}

/// Applies row pivots and forward/back substitution in place for a row-major
/// `(n x rhs_cols)` right-hand side matrix.
fn lu_backsolve(lu: &[f64], pivots: &[usize], n: usize, rhs: &mut [f64], rhs_cols: usize) {
    if n == 0 || rhs_cols == 0 {
        return;
    }

    for (r, &piv) in pivots.iter().enumerate() {
        if piv != r {
            exchange_rows(rhs, rhs_cols, r, piv);
        }
    }

    // Forward sweep: L * Y = P * B.
    for r in 1..n {
        let (solved, tail) = rhs.split_at_mut(r * rhs_cols);
        let dst = &mut tail[..rhs_cols];
        let l_row = &lu[r * n..r * n + r];
        for (k, &l_rk) in l_row.iter().enumerate() {
            if l_rk != 0.0 {
                let src = &solved[k * rhs_cols..(k + 1) * rhs_cols];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d -= l_rk * s;
                }
            }
        }
    }

    // Backward sweep: U * X = Y.
    for r in (0..n).rev() {
        let (prefix, below) = rhs.split_at_mut((r + 1) * rhs_cols);
        let dst = &mut prefix[r * rhs_cols..(r + 1) * rhs_cols];
        let u_row = &lu[r * n..(r + 1) * n];
        for k in (r + 1)..n {
            let u_rk = u_row[k];
            if u_rk != 0.0 {
                let src = &below[(k - r - 1) * rhs_cols..(k - r) * rhs_cols];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d -= u_rk * s;
                }
            }
        }
        let inv_u = 1.0 / u_row[r];
        for d in dst.iter_mut() {
            *d *= inv_u;
        }
    }
}

fn solve_dense_lu(mat: &mut [f64], n: usize, rhs: &mut [f64], rhs_cols: usize) -> bool {
    let Some(pivots) = lu_decompose_blocked(mat, n) else {
        return false;
    };
    lu_backsolve(mat, &pivots, n, rhs, rhs_cols);
    true
}

impl Rbf {
    /// Binds `points` to a reference `cage` in the same coordinate space.
    /// Returns `None` if the cage has fewer than 4 distinct vertices or is singular.
    pub fn new(cage: &[Vec3], points: &[Vec3]) -> Option<Rbf> {
        let welded = weld(cage);
        if welded.len() < 4 {
            return None;
        }
        let active_idx = gather_active_centres(&welded, points);
        let n = active_idx.len();
        if n == 0 {
            return None;
        }
        let centres: Vec<Vec3> = active_idx.iter().map(|&i| welded[i].0).collect();
        let dim = n + 4;
        let mut system = build_saddle_matrix(&centres);

        let m = points.len();
        let mut rhs = vec![0.0f64; dim * m];
        for (col, &pt) in points.iter().enumerate() {
            for row in 0..n {
                rhs[row * m + col] = pt.distance(centres[row]) as f64;
            }
            let poly = [1.0, pt.x as f64, pt.y as f64, pt.z as f64];
            for (k, val) in poly.into_iter().enumerate() {
                rhs[(n + k) * m + col] = val;
            }
        }

        if !solve_dense_lu(&mut system, dim, &mut rhs, m) {
            return None;
        }

        let mut weights = Vec::with_capacity(m * n);
        for col in 0..m {
            for row in 0..n {
                weights.push(rhs[row * m + col] as f32);
            }
        }

        Some(Rbf {
            centre_vertex: active_idx.iter().map(|&i| welded[i].1).collect(),
            centres,
            weights,
        })
    }

    /// Computes displaced mesh positions for a moved `cage`.
    pub fn deform(&self, points: &[Vec3], cage: &[Vec3]) -> Vec<Vec3> {
        let n = self.centres.len();
        let shifts: Vec<Vec3> = self
            .centre_vertex
            .iter()
            .zip(&self.centres)
            .map(|(&v_idx, &ref_pos)| cage.get(v_idx).map_or(Vec3::ZERO, |&cur| cur - ref_pos))
            .collect();
        points
            .iter()
            .zip(self.weights.chunks_exact(n))
            .map(|(&pt, w_row)| {
                let mut delta = Vec3::ZERO;
                for (&w, &d) in w_row.iter().zip(&shifts) {
                    delta += d * w;
                }
                pt + delta
            })
            .collect()
    }

    pub fn centres(&self) -> usize {
        self.centres.len()
    }
}

/// Evaluates the polyharmonic RBF displacement field taking `rest` to `goal` at `points`.
pub fn fit_points(rest: &[Vec3], goal: &[Vec3], points: &[Vec3]) -> Option<Vec<Vec3>> {
    fit_points_near(rest, goal, points, points)
}

/// Evaluates the RBF displacement field with active centres chosen near `mesh`,
/// sampled at `points`.
pub fn fit_points_near(
    rest: &[Vec3],
    goal: &[Vec3],
    mesh: &[Vec3],
    points: &[Vec3],
) -> Option<Vec<Vec3>> {
    let welded = weld(rest);
    if welded.len() < 4 || goal.len() < rest.len() {
        return None;
    }
    let active_idx = gather_active_centres(&welded, mesh);
    let n = active_idx.len();
    if n == 0 {
        return None;
    }
    let centres: Vec<Vec3> = active_idx.iter().map(|&i| welded[i].0).collect();
    let dim = n + 4;
    let mut system = build_saddle_matrix(&centres);

    let mut rhs = vec![0.0f64; dim * 3];
    for (row, &slot) in active_idx.iter().enumerate() {
        let disp = goal[welded[slot].1] - welded[slot].0;
        rhs[row * 3] = disp.x as f64;
        rhs[row * 3 + 1] = disp.y as f64;
        rhs[row * 3 + 2] = disp.z as f64;
    }

    if !solve_dense_lu(&mut system, dim, &mut rhs, 3) {
        return None;
    }

    let vec_at = |k: usize| DVec3::new(rhs[k * 3], rhs[k * 3 + 1], rhs[k * 3 + 2]);
    let p0 = vec_at(n);
    let px = vec_at(n + 1);
    let py = vec_at(n + 2);
    let pz = vec_at(n + 3);
    let rad: Vec<DVec3> = (0..n).map(vec_at).collect();

    Some(
        points
            .iter()
            .map(|&pt| {
                let mut acc = p0 + px * pt.x as f64 + py * pt.y as f64 + pz * pt.z as f64;
                for (&coeff, &ctr) in rad.iter().zip(&centres) {
                    acc += coeff * pt.distance(ctr) as f64;
                }
                pt + acc.as_vec3()
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Vec<Vec3> {
        let mut v = Vec::new();
        for x in [-1.0, 0.0, 1.0] {
            for y in [-1.0, 0.0, 1.0] {
                for z in [-1.0, 0.0, 1.0] {
                    if x != 0.0 || y != 0.0 || z != 0.0 {
                        v.push(Vec3::new(x, y, z));
                    }
                }
            }
        }
        v
    }

    #[test]
    fn reproduces_affine_motion_exactly() {
        let c = cube();
        let pts = vec![Vec3::new(0.2, 0.3, -0.1), Vec3::new(0.9, -0.5, 0.4), Vec3::ZERO];
        let rbf = Rbf::new(&c, &pts).unwrap();
        let m = glam::Mat3::from_rotation_z(0.5) * glam::Mat3::from_diagonal(Vec3::new(1.2, 0.8, 1.1));
        let t = Vec3::new(3.0, -2.0, 0.5);
        let moved: Vec<Vec3> = c.iter().map(|p| m * *p + t).collect();
        let out = rbf.deform(&pts, &moved);
        for (p, q) in pts.iter().zip(&out) {
            let want = m * *p + t;
            assert!(q.distance(want) < 1e-4, "{q} vs {want}");
        }
    }

    #[test]
    fn interpolates_cage_points() {
        let c = cube();
        let rbf = Rbf::new(&c, &c).unwrap();
        let mut moved = c.clone();
        moved[0] += Vec3::new(0.5, -0.3, 0.2);
        let out = rbf.deform(&c, &moved);
        for (a, b) in out.iter().zip(&moved) {
            assert!(a.distance(*b) < 1e-4, "{a} vs {b}");
        }
    }

    #[test]
    fn fit_points_matches_rbf() {
        let c = cube();
        let pts = vec![Vec3::new(0.2, 0.3, -0.1), Vec3::new(0.9, -0.5, 0.4)];
        let goal: Vec<Vec3> = c
            .iter()
            .map(|p| *p + Vec3::new(p.y * 0.2, 0.0, p.x * p.x * 0.1))
            .collect();
        let a = Rbf::new(&c, &pts).unwrap().deform(&pts, &goal);
        let b = fit_points(&c, &goal, &pts).unwrap();
        for (x, y) in a.iter().zip(&b) {
            assert!(x.distance(*y) < 1e-4, "{x} vs {y}");
        }
    }

    #[test]
    fn weld_keeps_last_duplicate() {
        let mut c = cube();
        let first = c[0];
        c.push(first);
        let w = weld(&c);
        assert_eq!(w.len(), 26);
        assert_eq!(w[0].1, 26);
    }

    #[test]
    fn multi_panel_blocked_lu_reproduces_affine_shell() {
        let mut cage = Vec::new();
        for ix in -2i32..=2 {
            for iy in -2i32..=2 {
                for iz in -2i32..=2 {
                    if ix.abs() == 2 || iy.abs() == 2 || iz.abs() == 2 {
                        cage.push(Vec3::new(ix as f32 * 0.5, iy as f32 * 0.5, iz as f32 * 0.5));
                    }
                }
            }
        }
        assert!(cage.len() > PANEL_WIDTH * 2);
        let mesh: Vec<Vec3> = cage.iter().map(|&p| p * 0.8).collect();
        let xform = glam::Mat3::from_rotation_x(0.35) * 1.1;
        let shift = Vec3::new(-0.4, 0.25, 0.6);
        let target: Vec<Vec3> = cage.iter().map(|&p| xform * p + shift).collect();

        let result = fit_points(&cage, &target, &mesh).unwrap();
        for (got, &orig) in result.iter().zip(&mesh) {
            let expected = xform * orig + shift;
            assert!(got.distance(expected) < 1e-3, "{got} vs {expected}");
        }
    }
}
