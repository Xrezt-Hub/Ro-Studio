//! Layered-clothing cage deformation via polyharmonic radial basis interpolation.
//!
//! Uses the linear radial kernel `phi(r) = r` augmented with a linear polynomial
//! `[Phi, P; P^T, 0]` so affine transforms are reproduced exactly. Duplicate
//! cage vertices are welded (keeping the last vertex index at each position),
//! and only cage centres near the target mesh are included in the solve.

use std::collections::HashMap;

use glam::{DVec3, Vec3};

/// Number of nearest welded cage vertices collected per mesh point.
pub const NEAREST: usize = 6;

/// Tile width for cache-friendly blocked right-looking LU factorization.
const LU_BLOCK_SIZE: usize = 32;

/// Pivoting tolerance below which the saddle-point matrix is treated as singular.
const PIVOT_EPS: f64 = 1e-12;

pub struct Rbf {
    /// Cage vertex index associated with each active centre.
    pub centre_vertex: Vec<usize>,
    centres: Vec<Vec3>,
    /// Row-major flat weight table (`points.len() * centres.len()`).
    weights: Vec<f32>,
}

/// Quantized position key for welding coincident cage vertices (1e-5 stud grid).
#[inline]
fn weld_key(p: Vec3) -> (i64, i64, i64) {
    (
        (p.x as f64 * 1e5).round() as i64,
        (p.y as f64 * 1e5).round() as i64,
        (p.z as f64 * 1e5).round() as i64,
    )
}

/// Welds cage vertices by position, retaining the last vertex index for each
/// distinct spatial location.
pub fn weld(cage: &[Vec3]) -> Vec<(Vec3, usize)> {
    let mut index_by_key: HashMap<(i64, i64, i64), usize> = HashMap::with_capacity(cage.len());
    let mut welded: Vec<(Vec3, usize)> = Vec::with_capacity(cage.len());
    for (idx, &pos) in cage.iter().enumerate() {
        let k = weld_key(pos);
        if let Some(&slot) = index_by_key.get(&k) {
            welded[slot].1 = idx;
        } else {
            index_by_key.insert(k, welded.len());
            welded.push((pos, idx));
        }
    }
    welded
}

fn find_k_nearest(points: &[(Vec3, usize)], query: Vec3, k: usize, out: &mut Vec<(f32, usize)>) {
    out.clear();
    for (idx, &(pos, _)) in points.iter().enumerate() {
        let dist_sq = pos.distance_squared(query);
        if out.len() < k || dist_sq < out[out.len() - 1].0 {
            let insert_at = out.partition_point(|entry| entry.0 <= dist_sq);
            out.insert(insert_at, (dist_sq, idx));
            if out.len() > k {
                out.pop();
            }
        }
    }
}

fn select_active_centres(welded: &[(Vec3, usize)], probe_points: &[Vec3]) -> Vec<usize> {
    let mut active = vec![false; welded.len()];
    let mut scratch = Vec::with_capacity(NEAREST + 1);
    for &p in probe_points {
        find_k_nearest(welded, p, NEAREST, &mut scratch);
        for &(_, idx) in &scratch {
            active[idx] = true;
        }
    }
    (0..welded.len()).filter(|&i| active[i]).collect()
}

/// Populates the symmetric saddle-point matrix `[Phi, P; P^T, 0]` of order `n + 4`.
fn assemble_rbf_matrix(centres: &[Vec3]) -> Vec<f64> {
    let n = centres.len();
    let dim = n + 4;
    let mut mat = vec![0.0f64; dim * dim];
    for i in 0..n {
        let ci = centres[i];
        let row_i = i * dim;
        for j in (i + 1)..n {
            let dist = ci.distance(centres[j]) as f64;
            mat[row_i + j] = dist;
            mat[j * dim + i] = dist;
        }
        let poly = [1.0, ci.x as f64, ci.y as f64, ci.z as f64];
        for (k, v) in poly.into_iter().enumerate() {
            mat[row_i + n + k] = v;
            mat[(n + k) * dim + i] = v;
        }
    }
    mat
}

/// Swaps two distinct rows of a row-major matrix with stride `cols`.
#[inline]
fn swap_rows(buf: &mut [f64], cols: usize, r0: usize, r1: usize) {
    if r0 == r1 {
        return;
    }
    let (lo, hi) = if r0 < r1 { (r0, r1) } else { (r1, r0) };
    let (left, right) = buf.split_at_mut(hi * cols);
    left[lo * cols..(lo + 1) * cols].swap_with_slice(&mut right[..cols]);
}

/// In-place blocked right-looking LU factorization with partial pivoting.
///
/// Stores `U` on and above the diagonal and the strict lower-triangular
/// multipliers of `L` (unit diagonal implicit) below the diagonal.
/// Returns `Some(pivots)` on success, or `None` if singular.
fn factor_lu_blocked(a: &mut [f64], n: usize) -> Option<Vec<usize>> {
    let mut pivots = vec![0usize; n];
    let mut kb = 0usize;

    while kb < n {
        let jb = (n - kb).min(LU_BLOCK_SIZE);
        let end = kb + jb;

        // 1. Panel factorization for columns kb..end.
        for c in kb..end {
            let mut piv = c;
            let mut best = a[c * n + c].abs();
            for r in (c + 1)..n {
                let v = a[r * n + c].abs();
                if v > best {
                    best = v;
                    piv = r;
                }
            }
            if !best.is_finite() || best < PIVOT_EPS {
                return None;
            }
            pivots[c] = piv;
            if piv != c {
                swap_rows(a, n, c, piv);
            }

            let inv_diag = 1.0 / a[c * n + c];
            let (top, bot) = a.split_at_mut((c + 1) * n);
            let piv_row = &top[c * n..c * n + end];
            for row in bot.chunks_exact_mut(n) {
                let mult = row[c] * inv_diag;
                row[c] = mult;
                if mult != 0.0 {
                    for j in (c + 1)..end {
                        row[j] -= mult * piv_row[j];
                    }
                }
            }
        }

        if end < n {
            // 2. Triangular solve L11 * U12 = A12 (row-major contiguous inner loop).
            for r in (kb + 1)..end {
                let (above, curr_and_below) = a.split_at_mut(r * n);
                let (l_row, rest) = curr_and_below.split_at_mut(end);
                let dst = &mut rest[..n - end];
                for c in kb..r {
                    let mult = l_row[c];
                    if mult != 0.0 {
                        let src = &above[c * n + end..c * n + n];
                        for (d, &s) in dst.iter_mut().zip(src) {
                            *d -= mult * s;
                        }
                    }
                }
            }

            // 3. Trailing submatrix rank-jb update: A22 -= L21 * U12 (ikj order).
            let (top, bot) = a.split_at_mut(end * n);
            for row in bot.chunks_exact_mut(n) {
                let (l_part, dst) = row.split_at_mut(end);
                for p in kb..end {
                    let l_ip = l_part[p];
                    if l_ip != 0.0 {
                        let u_row = &top[p * n + end..p * n + n];
                        for (d, &u) in dst.iter_mut().zip(u_row) {
                            *d -= l_ip * u;
                        }
                    }
                }
            }
        }

        kb = end;
    }

    Some(pivots)
}

/// Solves `P A X = P B` in place using the factors from `factor_lu_blocked`.
/// `rhs` is row-major with shape `(n, m)` so all inner loops are unit-stride.
fn solve_lu_in_place(lu: &[f64], pivots: &[usize], n: usize, rhs: &mut [f64], m: usize) {
    if m == 0 || n == 0 {
        return;
    }

    // Apply row permutations P * B.
    for (c, &piv) in pivots.iter().enumerate() {
        if piv != c {
            swap_rows(rhs, m, c, piv);
        }
    }

    // Forward substitution: L * Y = P * B.
    for r in 1..n {
        let (prev, curr_and_rest) = rhs.split_at_mut(r * m);
        let dst = &mut curr_and_rest[..m];
        let lu_row = &lu[r * n..r * n + r];
        for (c, &mult) in lu_row.iter().enumerate() {
            if mult != 0.0 {
                let src = &prev[c * m..(c + 1) * m];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d -= mult * s;
                }
            }
        }
    }

    // Back substitution: U * X = Y.
    for r in (0..n).rev() {
        let (up_to_r, after_r) = rhs.split_at_mut((r + 1) * m);
        let dst = &mut up_to_r[r * m..(r + 1) * m];
        let lu_row = &lu[r * n..(r + 1) * n];
        for c in (r + 1)..n {
            let u_rc = lu_row[c];
            if u_rc != 0.0 {
                let src = &after_r[(c - r - 1) * m..(c - r) * m];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d -= u_rc * s;
                }
            }
        }
        let inv_diag = 1.0 / lu_row[r];
        for d in dst.iter_mut() {
            *d *= inv_diag;
        }
    }
}

fn solve_system(a: &mut [f64], n: usize, rhs: &mut [f64], m: usize) -> bool {
    let Some(pivots) = factor_lu_blocked(a, n) else {
        return false;
    };
    solve_lu_in_place(a, &pivots, n, rhs, m);
    true
}

impl Rbf {
    /// Binds `points` (the mesh) to the reference `cage` (vertex positions in
    /// the same space). Returns `None` when the cage is empty or degenerate.
    pub fn new(cage: &[Vec3], points: &[Vec3]) -> Option<Rbf> {
        let welded = weld(cage);
        if welded.len() < 4 {
            return None;
        }
        let sel = select_active_centres(&welded, points);
        let n = sel.len();
        if n == 0 {
            return None;
        }
        let centres: Vec<Vec3> = sel.iter().map(|&i| welded[i].0).collect();
        let dim = n + 4;
        let mut a = assemble_rbf_matrix(&centres);

        let m = points.len();
        let mut rhs = vec![0.0f64; dim * m];
        for (x, &p) in points.iter().enumerate() {
            for j in 0..n {
                rhs[j * m + x] = p.distance(centres[j]) as f64;
            }
            let poly = [1.0, p.x as f64, p.y as f64, p.z as f64];
            for (k, v) in poly.into_iter().enumerate() {
                rhs[(n + k) * m + x] = v;
            }
        }

        if !solve_system(&mut a, dim, &mut rhs, m) {
            return None;
        }

        let mut weights = Vec::with_capacity(m * n);
        for x in 0..m {
            for j in 0..n {
                weights.push(rhs[j * m + x] as f32);
            }
        }

        Some(Rbf {
            centre_vertex: sel.iter().map(|&i| welded[i].1).collect(),
            centres,
            weights,
        })
    }

    /// Evaluates displaced mesh positions for a deformed `cage`.
    pub fn deform(&self, points: &[Vec3], cage: &[Vec3]) -> Vec<Vec3> {
        let n = self.centres.len();
        let deltas: Vec<Vec3> = self
            .centre_vertex
            .iter()
            .zip(&self.centres)
            .map(|(&v, &c)| cage.get(v).map_or(Vec3::ZERO, |&q| q - c))
            .collect();
        points
            .iter()
            .zip(self.weights.chunks_exact(n))
            .map(|(&p, row)| {
                let mut disp = Vec3::ZERO;
                for (&w, &d) in row.iter().zip(&deltas) {
                    disp += d * w;
                }
                p + disp
            })
            .collect()
    }

    pub fn centres(&self) -> usize {
        self.centres.len()
    }
}

/// Moves `points` by the radial basis displacement field mapping `rest` to `goal`.
pub fn fit_points(rest: &[Vec3], goal: &[Vec3], points: &[Vec3]) -> Option<Vec<Vec3>> {
    fit_points_near(rest, goal, points, points)
}

/// Like [`fit_points`], choosing active cage centres near `mesh` while
/// evaluating the resulting displacement field at `points`.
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
    let sel = select_active_centres(&welded, mesh);
    let n = sel.len();
    if n == 0 {
        return None;
    }
    let centres: Vec<Vec3> = sel.iter().map(|&i| welded[i].0).collect();
    let dim = n + 4;
    let mut a = assemble_rbf_matrix(&centres);

    let mut rhs = vec![0.0f64; dim * 3];
    for (i, &sel_idx) in sel.iter().enumerate() {
        let delta = goal[welded[sel_idx].1] - welded[sel_idx].0;
        rhs[i * 3] = delta.x as f64;
        rhs[i * 3 + 1] = delta.y as f64;
        rhs[i * 3 + 2] = delta.z as f64;
    }

    if !solve_system(&mut a, dim, &mut rhs, 3) {
        return None;
    }

    let coeff = |k: usize| DVec3::new(rhs[k * 3], rhs[k * 3 + 1], rhs[k * 3 + 2]);
    let c_const = coeff(n);
    let c_x = coeff(n + 1);
    let c_y = coeff(n + 2);
    let c_z = coeff(n + 3);
    let rad_coeffs: Vec<DVec3> = (0..n).map(coeff).collect();

    Some(
        points
            .iter()
            .map(|&p| {
                let mut sum = c_const + c_x * p.x as f64 + c_y * p.y as f64 + c_z * p.z as f64;
                for (&w, &c) in rad_coeffs.iter().zip(&centres) {
                    sum += w * p.distance(c) as f64;
                }
                p + sum.as_vec3()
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
    fn unmoved_cage_keeps_the_mesh() {
        let c = cube();
        let pts = vec![Vec3::new(0.2, 0.3, -0.1), Vec3::new(0.9, -0.5, 0.4)];
        let r = Rbf::new(&c, &pts).unwrap();
        for (a, b) in r.deform(&pts, &c).iter().zip(&pts) {
            assert!(a.distance(*b) < 1e-4);
        }
    }

    #[test]
    fn affine_moves_are_reproduced() {
        let c = cube();
        let pts = vec![Vec3::new(0.2, 0.3, -0.1), Vec3::new(0.9, -0.5, 0.4)];
        let r = Rbf::new(&c, &pts).unwrap();
        let m = glam::Mat3::from_rotation_z(0.6) * 1.3;
        let moved: Vec<Vec3> = c.iter().map(|p| m * *p + Vec3::X).collect();
        for (a, b) in r.deform(&pts, &moved).iter().zip(&pts) {
            assert!(a.distance(m * *b + Vec3::X) < 1e-4, "{a} vs {}", m * *b + Vec3::X);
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
            assert!(x.distance(*y) < 1e-4, "{x} {y}");
        }
    }

    #[test]
    fn duplicates_read_the_last_vertex() {
        let mut c = cube();
        c.push(c[0]);
        let w = weld(&c);
        assert_eq!(w.len(), 26);
        assert_eq!(w[0].1, 26);
    }

    #[test]
    fn blocked_lu_handles_large_multi_block_system() {
        // 5x5x5 shell (98 points > LU_BLOCK_SIZE) verifies multi-panel trailing updates.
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
        assert!(cage.len() > LU_BLOCK_SIZE * 2);
        let mesh: Vec<Vec3> = cage.iter().map(|p| *p * 0.85).collect();
        let rot = glam::Mat3::from_rotation_y(0.4) * 1.15;
        let offset = Vec3::new(0.3, -0.2, 0.5);
        let moved: Vec<Vec3> = cage.iter().map(|p| rot * *p + offset).collect();

        let fitted = fit_points(&cage, &moved, &mesh).unwrap();
        for (got, &orig) in fitted.iter().zip(&mesh) {
            let expected = rot * orig + offset;
            assert!(got.distance(expected) < 1e-3, "{got} vs {expected}");
        }
    }
}
