//! 3D adornments drawn over the viewport: HandleAdornment subclasses
//! (Box, Sphere, Cylinder, Cone, Pyramid, Image, Line), Handles, ArcHandles,
//! SelectionBox, SelectionSphere, and SelectionPartLasso.
//!
//! Geometry is transformed into camera space, clipped against the near plane
//! (`z >= near`) before perspective projection so handles near or behind the
//! camera never invert or explode across the viewport, shaded with a
//! directional key light plus hemisphere ambient, sorted back-to-front (with
//! `AlwaysOnTop` adornments layered afterward by `ZIndex`), and tracked in
//! `cache_with.adorn_screen_rects` for accurate hover/click hit-testing.

use std::collections::HashSet;
use std::f32::consts::{FRAC_PI_4, PI, SQRT_2, TAU};

use egui::{Pos2, Shape, Stroke};
use glam::{DVec3, Mat3, Mat4, Vec3, Vec4};

use super::*;
use rostudio_core::math::Xform;
use rostudio_render::scene::{vec3_of, xform_of};

const HANDLE_R: f32 = 0.55;
const DEFAULT_ADORN_RGB: [f32; 3] = [13.0 / 255.0, 105.0 / 255.0, 172.0 / 255.0];
const SPHERE_LAT_RINGS: usize = 8;
const SPHERE_LON_SEGS: usize = 14;
const CONE_SEGS: usize = 20;
const RING_SEGS: usize = 48;
const ARC_RING_SEGS: usize = 64;

/// Returns true if `class` is a 3D adornment rendered by this module.
pub(super) fn is_adornment(class: &str) -> bool {
    doc::is_a(class, "HandleAdornment")
        || doc::is_a(class, "HandlesBase")
        || doc::is_a(class, "SelectionBox")
        || doc::is_a(class, "SelectionSphere")
        || doc::is_a(class, "SelectionPartLasso")
}

fn int_prop(d: &Document, r: Ref, name: &str, default: i32) -> i32 {
    match d.prop(r, name) {
        Some(Variant::Int32(v)) => v,
        Some(Variant::Int64(v)) => v.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
        Some(Variant::Float32(v)) if v.is_finite() => v.round() as i32,
        Some(Variant::Float64(v)) if v.is_finite() => v.round() as i32,
        _ => default,
    }
}

fn adornee(d: &Document, a: Ref) -> Option<(Xform, Vec3)> {
    let ad = match d.prop(a, "Adornee") {
        Some(Variant::Ref(r)) if d.exists(r) => r,
        _ => return None,
    };
    part_or_model_bounds(d, ad)
}

fn part_or_model_bounds(d: &Document, target: Ref) -> Option<(Xform, Vec3)> {
    let class = d.class_of(target)?;
    if doc::is_a(&class, "BasePart") {
        return Some((
            xform_of(d, target)?,
            vec3_of(d.prop(target, "Size")).unwrap_or(Vec3::ONE),
        ));
    }
    if class == "Model" {
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for r in d.subtree(target) {
            if d.class_of(r).is_some_and(|c| doc::is_a(&c, "BasePart")) {
                if let (Some(x), Some(s)) = (xform_of(d, r), vec3_of(d.prop(r, "Size"))) {
                    let e = x.rot.x_axis.abs() * s.x * 0.5
                        + x.rot.y_axis.abs() * s.y * 0.5
                        + x.rot.z_axis.abs() * s.z * 0.5;
                    lo = lo.min(x.pos - e);
                    hi = hi.max(x.pos + e);
                }
            }
        }
        if lo.x <= hi.x {
            return Some((
                Xform {
                    pos: (lo + hi) * 0.5,
                    rot: Mat3::IDENTITY,
                },
                hi - lo,
            ));
        }
    }
    None
}

/// Resolves the world origin of a `Humanoid` referenced by `SelectionPartLasso`.
fn humanoid_origin(d: &Document, hum: Ref) -> Option<Vec3> {
    if !d.exists(hum) {
        return None;
    }
    if let Some(Variant::Ref(rp)) = d.prop(hum, "RootPart") {
        if d.exists(rp) {
            if let Some(xf) = xform_of(d, rp) {
                return Some(xf.pos);
            }
        }
    }
    let parent = d.dom.get_by_ref(hum)?.parent();
    if !d.exists(parent) {
        return None;
    }
    if let Some(Variant::Ref(pp)) = d.prop(parent, "PrimaryPart") {
        if d.exists(pp) {
            if let Some(xf) = xform_of(d, pp) {
                return Some(xf.pos);
            }
        }
    }
    for name in ["HumanoidRootPart", "Torso", "UpperTorso", "Head"] {
        if let Some(child) = d.find_child(parent, name) {
            if let Some(xf) = xform_of(d, child) {
                return Some(xf.pos);
            }
        }
    }
    for &child in children_slice(d, parent) {
        if d.class_of(child).is_some_and(|c| doc::is_a(&c, "BasePart")) {
            if let Some(xf) = xform_of(d, child) {
                return Some(xf.pos);
            }
        }
    }
    None
}

/// Resolves the two endpoints `(origin, target)` of a `SelectionPartLasso`.
fn lasso_endpoints(d: &Document, a: Ref) -> Option<(Vec3, Vec3)> {
    let hum = match d.prop(a, "Humanoid") {
        Some(Variant::Ref(r)) if d.exists(r) => r,
        _ => return None,
    };
    let origin = humanoid_origin(d, hum)?;
    let target = match d.prop(a, "Part") {
        Some(Variant::Ref(p)) if d.exists(p) => {
            part_or_model_bounds(d, p).map(|(xf, _)| xf.pos)?
        }
        _ => adornee(d, a).map(|(xf, _)| xf.pos)?,
    };
    Some((origin, target))
}

#[inline]
fn then(a: &Xform, b: &Xform) -> Xform {
    Xform {
        pos: a.apply(b.pos),
        rot: a.rot * b.rot,
    }
}

// ------------------------------------------------------------------ camera space & clipping

/// Camera-space near-plane clipping and projection helper.
///
/// Camera-space coordinates use `(right, up, forward)` where `z > 0` is in
/// front of the camera and `z >= near` is in front of the near clipping plane.
struct CamProj {
    cam_pos: Vec3,
    cam_pos_d: DVec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    proj: Mat4,
    rect: Rect,
    near: f32,
    is_ortho: bool,
}

impl CamProj {
    fn new(cam: &Camera, rect: Rect) -> Self {
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
        let is_ortho = cam.ortho.is_some();
        Self {
            cam_pos: cam.pos,
            cam_pos_d: cam.pos.as_dvec3(),
            right: cam.right(),
            up: cam.up(),
            forward: cam.forward(),
            proj: cam.proj(aspect),
            rect,
            near: if is_ortho { 1e-4 } else { mech::NEAR.max(1e-3) },
            is_ortho,
        }
    }

    #[inline]
    fn world_to_cam(&self, world: Vec3) -> Vec3 {
        let d = (world.as_dvec3() - self.cam_pos_d).as_vec3();
        Vec3::new(d.dot(self.right), d.dot(self.up), d.dot(self.forward))
    }

    #[inline]
    fn project_cam(&self, cam_pt: Vec3) -> Option<Pos2> {
        if !cam_pt.is_finite() || cam_pt.z < self.near - 1e-4 {
            return None;
        }
        // Camera::proj uses right-handed view space where forward is -Z.
        let clip = self.proj * Vec4::new(cam_pt.x, cam_pt.y, -cam_pt.z, 1.0);
        if !clip.w.is_finite() || clip.w <= 1e-5 {
            return None;
        }
        let inv_w = 1.0 / clip.w;
        let ndc_x = clip.x * inv_w;
        let ndc_y = clip.y * inv_w;
        let sx = self.rect.min.x + (ndc_x + 1.0) * 0.5 * self.rect.width();
        let sy = self.rect.min.y + (1.0 - ndc_y) * 0.5 * self.rect.height();
        if sx.is_finite() && sy.is_finite() {
            Some(Pos2::new(sx, sy))
        } else {
            None
        }
    }

    #[inline]
    fn project_world(&self, world: Vec3) -> Option<Pos2> {
        self.project_cam(self.world_to_cam(world))
    }

    fn project_segment(&self, a_world: Vec3, b_world: Vec3) -> Option<(Pos2, Pos2)> {
        let a_cam = self.world_to_cam(a_world);
        let b_cam = self.world_to_cam(b_world);
        let (ca, cb) = clip_segment_near(a_cam, b_cam, self.near)?;
        Some((self.project_cam(ca)?, self.project_cam(cb)?))
    }

    fn project_polygon(&self, verts_world: &[Vec3]) -> Option<Vec<Pos2>> {
        let mut cam_verts = [Vec3::ZERO; 4];
        if verts_world.len() < 3 || verts_world.len() > 4 {
            return None;
        }
        for (i, &w) in verts_world.iter().enumerate() {
            cam_verts[i] = self.world_to_cam(w);
        }
        let clipped = clip_polygon_near(&cam_verts[..verts_world.len()], self.near);
        if clipped.len() < 3 {
            return None;
        }
        let mut pts = Vec::with_capacity(clipped.len());
        for v in clipped {
            pts.push(self.project_cam(v)?);
        }
        // Normalize screen-space winding for egui's convex polygon fill.
        let area: f32 = (0..pts.len())
            .map(|i| {
                let (p0, p1) = (pts[i], pts[(i + 1) % pts.len()]);
                p0.x * p1.y - p1.x * p0.y
            })
            .sum();
        if !area.is_finite() || area.abs() < 1e-4 {
            return None;
        }
        if area < 0.0 {
            pts.reverse();
        }
        Some(pts)
    }

    #[inline]
    fn view_dir_from(&self, world_pt: Vec3) -> Vec3 {
        if self.is_ortho {
            -self.forward
        } else {
            (self.cam_pos - world_pt).normalize_or_zero()
        }
    }

    #[inline]
    fn depth_key(&self, world_pt: Vec3) -> f32 {
        if self.is_ortho {
            self.world_to_cam(world_pt).z
        } else {
            (world_pt - self.cam_pos).length_squared()
        }
    }
}

/// Clips a camera-space segment `(a, b)` against the near plane `z >= near`.
fn clip_segment_near(a: Vec3, b: Vec3, near: f32) -> Option<(Vec3, Vec3)> {
    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    let a_in = a.z >= near;
    let b_in = b.z >= near;
    match (a_in, b_in) {
        (true, true) => Some((a, b)),
        (false, false) => None,
        (true, false) => {
            let dz = b.z - a.z;
            if dz.abs() < 1e-8 {
                return None;
            }
            let t = ((near - a.z) / dz).clamp(0.0, 1.0);
            let mut m = a.lerp(b, t);
            m.z = near;
            Some((a, m))
        }
        (false, true) => {
            let dz = b.z - a.z;
            if dz.abs() < 1e-8 {
                return None;
            }
            let t = ((near - a.z) / dz).clamp(0.0, 1.0);
            let mut m = a.lerp(b, t);
            m.z = near;
            Some((m, b))
        }
    }
}

/// Clips a convex camera-space polygon against the near plane `z >= near`
/// using Sutherland-Hodgman half-space clipping.
fn clip_polygon_near(verts: &[Vec3], near: f32) -> Vec<Vec3> {
    let n = verts.len();
    if n < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(n + 2);
    let mut prev = verts[n - 1];
    if !prev.is_finite() {
        return Vec::new();
    }
    let mut prev_in = prev.z >= near;

    for &curr in verts {
        if !curr.is_finite() {
            return Vec::new();
        }
        let curr_in = curr.z >= near;
        if curr_in != prev_in {
            let dz = curr.z - prev.z;
            if dz.abs() >= 1e-8 {
                let t = ((near - prev.z) / dz).clamp(0.0, 1.0);
                let mut m = prev.lerp(curr, t);
                m.z = near;
                out.push(m);
            }
        }
        if curr_in {
            out.push(curr);
        }
        prev = curr;
        prev_in = curr_in;
    }

    if out.len() < 3 {
        out.clear();
    }
    out
}

// ------------------------------------------------------------------ shading & bounds

/// Directional key light + hemisphere ambient + subtle camera fill shading.
fn shade_color(base_rgb: [f32; 3], normal: Vec3, view_dir: Vec3, alpha: f32) -> Color32 {
    let n = normal.normalize_or_zero();
    let v = view_dir.normalize_or_zero();
    // Classic upper-front-right directional key light.
    let key_dir = Vec3::new(0.45, 0.80, 0.40).normalize();
    let hemi = 0.24 + 0.24 * (n.y * 0.5 + 0.5);
    let key_diffuse = n.dot(key_dir).max(0.0) * 0.50;
    let view_fill = n.dot(v).max(0.0) * 0.12;
    let shade = (hemi + key_diffuse + view_fill).clamp(0.26, 1.10);
    rgba(
        [
            (base_rgb[0] * shade).clamp(0.0, 1.0),
            (base_rgb[1] * shade).clamp(0.0, 1.0),
            (base_rgb[2] * shade).clamp(0.0, 1.0),
        ],
        alpha,
    )
}

#[derive(Default)]
struct Bounds2D {
    rect: Option<Rect>,
}

impl Bounds2D {
    #[inline]
    fn include_point(&mut self, p: Pos2) {
        if !p.x.is_finite() || !p.y.is_finite() {
            return;
        }
        self.rect = Some(match self.rect {
            Some(r) => r.union(Rect::from_min_max(p, p)),
            None => Rect::from_min_max(p, p),
        });
    }

    fn include_points(&mut self, pts: &[Pos2]) {
        for &p in pts {
            self.include_point(p);
        }
    }

    fn include_segment(&mut self, a: Pos2, b: Pos2, half_stroke: f32) {
        if !a.x.is_finite() || !a.y.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
            return;
        }
        let pad = half_stroke.max(0.5);
        let seg = Rect::from_two_pos(a, b).expand(pad);
        self.rect = Some(match self.rect {
            Some(r) => r.union(seg),
            None => seg,
        });
    }

    fn include_circle(&mut self, center: Pos2, radius: f32) {
        if !center.x.is_finite() || !center.y.is_finite() || !radius.is_finite() {
            return;
        }
        let r = radius.max(0.5);
        let c = Rect::from_center_size(center, egui::vec2(r * 2.0, r * 2.0));
        self.rect = Some(match self.rect {
            Some(cur) => cur.union(c),
            None => c,
        });
    }

    fn finish_clipped(self, viewport: Rect) -> Option<Rect> {
        let r = self.rect?;
        if !r.intersects(viewport) {
            return None;
        }
        let clipped = r.intersect(viewport);
        if clipped.min.x.is_finite()
            && clipped.min.y.is_finite()
            && clipped.max.x.is_finite()
            && clipped.max.y.is_finite()
            && clipped.min.x <= clipped.max.x
            && clipped.min.y <= clipped.max.y
        {
            Some(clipped)
        } else {
            None
        }
    }
}

// ------------------------------------------------------------------ solid mesh faces

#[derive(Clone, Copy)]
struct FacePoly {
    verts: [Vec3; 4],
    len: u8,
    normal: Vec3,
    two_sided: bool,
}

impl FacePoly {
    #[inline]
    fn tri(v0: Vec3, v1: Vec3, v2: Vec3, normal: Vec3, two_sided: bool) -> Self {
        Self {
            verts: [v0, v1, v2, Vec3::ZERO],
            len: 3,
            normal,
            two_sided,
        }
    }

    #[inline]
    fn quad(v0: Vec3, v1: Vec3, v2: Vec3, v3: Vec3, normal: Vec3, two_sided: bool) -> Self {
        Self {
            verts: [v0, v1, v2, v3],
            len: 4,
            normal,
            two_sided,
        }
    }

    #[inline]
    fn slice(&self) -> &[Vec3] {
        &self.verts[..self.len as usize]
    }

    #[inline]
    fn centroid(&self) -> Vec3 {
        let s = self.slice();
        let sum: Vec3 = s.iter().copied().sum();
        sum / s.len() as f32
    }
}

fn draw_shaded_faces(
    faces: &[FacePoly],
    base_rgb: [f32; 3],
    alpha: f32,
    cp: &CamProj,
    painter: &egui::Painter,
    bounds: &mut Bounds2D,
) {
    if alpha <= 0.0 || faces.is_empty() {
        return;
    }
    let mut visible: Vec<(f32, usize, Vec3, Vec3)> = Vec::with_capacity(faces.len());
    for (idx, f) in faces.iter().enumerate() {
        let centroid = f.centroid();
        let view_dir = cp.view_dir_from(centroid);
        let mut n = f.normal;
        if n.length_squared() < 1e-10 {
            let s = f.slice();
            n = (s[1] - s[0]).cross(s[2] - s[0]).normalize_or_zero();
        }
        let facing = n.dot(view_dir);
        if facing <= 0.0 {
            if f.two_sided {
                n = -n;
            } else {
                continue;
            }
        }
        visible.push((cp.depth_key(centroid), idx, n, view_dir));
    }
    // Painter's algorithm: farthest face first.
    visible.sort_by(|a, b| b.0.total_cmp(&a.0));

    for (_, idx, n, view_dir) in visible {
        let f = &faces[idx];
        if let Some(pts) = cp.project_polygon(f.slice()) {
            bounds.include_points(&pts);
            let col = shade_color(base_rgb, n, view_dir, alpha);
            painter.add(Shape::convex_polygon(pts, col, Stroke::NONE));
        }
    }
}

fn push_box_faces(out: &mut Vec<FacePoly>, xf: &Xform, size: Vec3, offset: Vec3) {
    if !size.is_finite() || size.x <= 0.0 || size.y <= 0.0 || size.z <= 0.0 {
        return;
    }
    let h = size * 0.5;
    let c = |x: f32, y: f32, z: f32| xf.apply(offset + Vec3::new(x * h.x, y * h.y, z * h.z));
    let nx = xf.rot.x_axis;
    let ny = xf.rot.y_axis;
    let nz = xf.rot.z_axis;
    out.push(FacePoly::quad(c(1., -1., -1.), c(1., 1., -1.), c(1., 1., 1.), c(1., -1., 1.), nx, false));
    out.push(FacePoly::quad(c(-1., -1., -1.), c(-1., -1., 1.), c(-1., 1., 1.), c(-1., 1., -1.), -nx, false));
    out.push(FacePoly::quad(c(-1., 1., -1.), c(-1., 1., 1.), c(1., 1., 1.), c(1., 1., -1.), ny, false));
    out.push(FacePoly::quad(c(-1., -1., -1.), c(1., -1., -1.), c(1., -1., 1.), c(-1., -1., 1.), -ny, false));
    out.push(FacePoly::quad(c(-1., -1., 1.), c(1., -1., 1.), c(1., 1., 1.), c(-1., 1., 1.), nz, false));
    out.push(FacePoly::quad(c(-1., -1., -1.), c(-1., 1., -1.), c(1., 1., -1.), c(1., -1., -1.), -nz, false));
}

fn push_sphere_faces(out: &mut Vec<FacePoly>, center: Vec3, radius: f32) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let unit_pt = |i: usize, j: usize| -> Vec3 {
        let phi = PI * (i as f32) / (SPHERE_LAT_RINGS as f32);
        let theta = TAU * (j as f32) / (SPHERE_LON_SEGS as f32);
        let sp = phi.sin();
        Vec3::new(sp * theta.cos(), phi.cos(), sp * theta.sin())
    };
    let north = center + Vec3::Y * radius;
    let south = center - Vec3::Y * radius;

    for i in 0..SPHERE_LAT_RINGS {
        for j in 0..SPHERE_LON_SEGS {
            let j1 = (j + 1) % SPHERE_LON_SEGS;
            if i == 0 {
                let p10 = center + unit_pt(1, j) * radius;
                let p11 = center + unit_pt(1, j1) * radius;
                let n = ((north + p11 + p10) / 3.0 - center).normalize_or_zero();
                out.push(FacePoly::tri(north, p11, p10, n, false));
            } else if i + 1 == SPHERE_LAT_RINGS {
                let p00 = center + unit_pt(i, j) * radius;
                let p01 = center + unit_pt(i, j1) * radius;
                let n = ((p00 + p01 + south) / 3.0 - center).normalize_or_zero();
                out.push(FacePoly::tri(p00, p01, south, n, false));
            } else {
                let p00 = center + unit_pt(i, j) * radius;
                let p01 = center + unit_pt(i, j1) * radius;
                let p11 = center + unit_pt(i + 1, j1) * radius;
                let p10 = center + unit_pt(i + 1, j) * radius;
                let n = ((p00 + p01 + p11 + p10) * 0.25 - center).normalize_or_zero();
                out.push(FacePoly::quad(p00, p01, p11, p10, n, false));
            }
        }
    }
}

fn push_cylinder_faces(
    out: &mut Vec<FacePoly>,
    xf: &Xform,
    radius: f32,
    inner_radius: f32,
    height: f32,
    angle_deg: f32,
) {
    if !radius.is_finite() || !height.is_finite() || radius <= 0.0 || height <= 0.0 {
        return;
    }
    let angle_clamped = if angle_deg.is_finite() {
        angle_deg.clamp(1.0, 360.0)
    } else {
        360.0
    };
    let is_full = angle_clamped >= 359.99;
    let angle_rad = angle_clamped.to_radians();
    let inner = if inner_radius.is_finite() {
        inner_radius.clamp(0.0, (radius - 1e-4).max(0.0))
    } else {
        0.0
    };
    let has_hole = inner > 1e-4;
    let segs = ((angle_clamped / 360.0) * 20.0).ceil().clamp(3.0, 24.0) as usize;
    let hz = height * 0.5;
    let z0 = Vec3::new(0.0, 0.0, -hz);
    let z1 = Vec3::new(0.0, 0.0, hz);
    let c0 = xf.apply(z0);
    let c1 = xf.apply(z1);
    let nz = xf.rot.z_axis;

    for i in 0..segs {
        let t0 = angle_rad * (i as f32) / (segs as f32);
        let t1 = angle_rad * ((i + 1) as f32) / (segs as f32);
        let d0 = Vec3::new(t0.cos(), t0.sin(), 0.0);
        let d1 = Vec3::new(t1.cos(), t1.sin(), 0.0);
        let radial_n = (xf.rot * (d0 + d1)).normalize_or_zero();

        let o00 = xf.apply(d0 * radius + z0);
        let o10 = xf.apply(d1 * radius + z0);
        let o11 = xf.apply(d1 * radius + z1);
        let o01 = xf.apply(d0 * radius + z1);
        // Outer cylindrical wall.
        out.push(FacePoly::quad(o00, o10, o11, o01, radial_n, false));

        if has_hole {
            let i00 = xf.apply(d0 * inner + z0);
            let i10 = xf.apply(d1 * inner + z0);
            let i11 = xf.apply(d1 * inner + z1);
            let i01 = xf.apply(d0 * inner + z1);
            // Inner cylindrical wall (facing inward).
            out.push(FacePoly::quad(i00, i01, i11, i10, -radial_n, false));
            // Annular front (+Z) and back (-Z) caps.
            out.push(FacePoly::quad(i01, o01, o11, i11, nz, false));
            out.push(FacePoly::quad(i00, i10, o10, o00, -nz, false));
        } else {
            // Solid front (+Z) and back (-Z) caps.
            out.push(FacePoly::tri(c1, o01, o11, nz, false));
            out.push(FacePoly::tri(c0, o10, o00, -nz, false));
        }
    }

    if !is_full {
        // Close the two radial cut faces for partial arc cylinders.
        let d_start = Vec3::X;
        let n_start = xf.rot * (-Vec3::Y);
        out.push(FacePoly::quad(
            xf.apply(d_start * inner + z0),
            xf.apply(d_start * radius + z0),
            xf.apply(d_start * radius + z1),
            xf.apply(d_start * inner + z1),
            n_start,
            false,
        ));

        let d_end = Vec3::new(angle_rad.cos(), angle_rad.sin(), 0.0);
        let n_end = xf.rot * Vec3::new(-angle_rad.sin(), angle_rad.cos(), 0.0);
        out.push(FacePoly::quad(
            xf.apply(d_end * inner + z0),
            xf.apply(d_end * inner + z1),
            xf.apply(d_end * radius + z1),
            xf.apply(d_end * radius + z0),
            n_end,
            false,
        ));
    }
}

fn push_cone_faces(out: &mut Vec<FacePoly>, xf: &Xform, radius: f32, height: f32, hollow: bool) {
    if !radius.is_finite() || !height.is_finite() || radius <= 0.0 || height <= 0.0 {
        return;
    }
    let apex = xf.apply(Vec3::new(0.0, 0.0, -height));
    let base_center = xf.pos;
    let base_n = xf.rot.z_axis;

    for i in 0..CONE_SEGS {
        let t0 = TAU * (i as f32) / (CONE_SEGS as f32);
        let t1 = TAU * ((i + 1) as f32) / (CONE_SEGS as f32);
        let b0 = xf.apply(Vec3::new(t0.cos() * radius, t0.sin() * radius, 0.0));
        let b1 = xf.apply(Vec3::new(t1.cos() * radius, t1.sin() * radius, 0.0));
        let side_n = (apex - b0).cross(b1 - b0).normalize_or_zero();
        out.push(FacePoly::tri(b0, apex, b1, side_n, hollow));
        if !hollow {
            out.push(FacePoly::tri(base_center, b0, b1, base_n, false));
        }
    }
}

fn push_pyramid_faces(out: &mut Vec<FacePoly>, xf: &Xform, size: f32, height: f32, sides: usize) {
    if !size.is_finite() || !height.is_finite() || size <= 0.0 || height <= 0.0 {
        return;
    }
    let n_sides = sides.clamp(3, 20);
    let apex = xf.apply(Vec3::new(0.0, 0.0, -height));
    let base_center = xf.pos;
    let base_n = xf.rot.z_axis;
    let (phase, r) = if n_sides == 4 {
        (FRAC_PI_4, size * 0.5 * SQRT_2)
    } else {
        (0.0, size * 0.5 / (PI / n_sides as f32).cos().max(0.25))
    };

    for i in 0..n_sides {
        let t0 = phase + TAU * (i as f32) / (n_sides as f32);
        let t1 = phase + TAU * ((i + 1) as f32) / (n_sides as f32);
        let b0 = xf.apply(Vec3::new(t0.cos() * r, t0.sin() * r, 0.0));
        let b1 = xf.apply(Vec3::new(t1.cos() * r, t1.sin() * r, 0.0));
        let side_n = (apex - b0).cross(b1 - b0).normalize_or_zero();
        out.push(FacePoly::tri(b0, apex, b1, side_n, false));
        out.push(FacePoly::tri(base_center, b0, b1, base_n, false));
    }
}

fn draw_clipped_ring(
    center: Vec3,
    u: Vec3,
    v: Vec3,
    radius: f32,
    segs: usize,
    stroke: Stroke,
    cp: &CamProj,
    painter: &egui::Painter,
    bounds: &mut Bounds2D,
) {
    if !radius.is_finite() || radius <= 0.0 {
        return;
    }
    let half_w = stroke.width * 0.5;
    let mut prev = center + u * radius;
    for i in 1..=segs {
        let t = (i as f32) / (segs as f32) * TAU;
        let curr = center + (u * t.cos() + v * t.sin()) * radius;
        if let Some((p0, p1)) = cp.project_segment(prev, curr) {
            bounds.include_segment(p0, p1, half_w);
            painter.line_segment([p0, p1], stroke);
        }
        prev = curr;
    }
}

fn draw_shaded_sphere_or_dot(
    center: Vec3,
    radius: f32,
    rgb: [f32; 3],
    alpha: f32,
    cam: &Camera,
    cp: &CamProj,
    painter: &egui::Painter,
    bounds: &mut Bounds2D,
    faces: &mut Vec<FacePoly>,
) {
    if !radius.is_finite() || radius <= 0.0 || alpha <= 0.0 {
        return;
    }
    let wpp = cam.world_per_px(cp.rect, center).max(1e-5);
    let approx_px = radius / wpp;
    // Use a fast shaded disc for tiny handles far from the camera, and a full
    // clipped shaded UV sphere when large enough for 3D shading to read cleanly.
    if approx_px < 3.5 {
        if let Some(p) = cp.project_world(center) {
            let r_px = approx_px.max(1.5);
            let col = shade_color(rgb, Vec3::Y, cp.view_dir_from(center), alpha);
            painter.circle_filled(p, r_px, col);
            bounds.include_circle(p, r_px);
        }
        return;
    }
    faces.clear();
    push_sphere_faces(faces, center, radius);
    draw_shaded_faces(faces, rgb, alpha, cp, painter, bounds);
}

// ------------------------------------------------------------------ sorting

#[derive(Clone, Copy, Debug)]
struct SortKey {
    always_on_top: bool,
    z_index: i32,
    dist_sq: f32,
    order: usize,
}

fn cmp_sort_keys(a: &SortKey, b: &SortKey) -> std::cmp::Ordering {
    match a.always_on_top.cmp(&b.always_on_top) {
        std::cmp::Ordering::Equal => {}
        ord => return ord,
    }
    if a.always_on_top {
        a.z_index
            .cmp(&b.z_index)
            .then_with(|| b.dist_sq.total_cmp(&a.dist_sq))
            .then_with(|| a.order.cmp(&b.order))
    } else {
        b.dist_sq
            .total_cmp(&a.dist_sq)
            .then_with(|| a.order.cmp(&b.order))
    }
}

struct PreparedAdorn {
    adorn_ref: Ref,
    class: String,
    key: SortKey,
    target: AdornTarget,
}

enum AdornTarget {
    Adornee { cf: Xform, size: Vec3 },
    Lasso { origin: Vec3, target: Vec3 },
}

// ------------------------------------------------------------------ Gui integration

impl Gui {
    /// Adornments the scripts made, under the LocalPlayer's PlayerGui and in
    /// Workspace (found with `sync_roots`' scan: `adorn_roots`).
    pub fn adorn_refs(&self) -> &std::collections::HashSet<Ref> {
        &self.adorn_roots
    }

    pub(super) fn draw_adornments(
        &mut self,
        _ctx: &egui::Context,
        d: &Document,
        cam: &Camera,
        rect: Rect,
        _store: &mut AssetStore,
        _doc_dir: Option<&std::path::Path>,
        painter: &egui::Painter,
    ) {
        self.cache_with.adorn_screen_rects.clear();
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }

        let mut seen = HashSet::new();
        let mut raw_list: Vec<Ref> = Vec::with_capacity(self.adorn_roots.len() + self.adorn_pg.len());
        for &r in &self.adorn_roots {
            if d.exists(r) && seen.insert(r) {
                raw_list.push(r);
            }
        }
        if !self.adorn_pg.is_empty() {
            if self.adorn_pg_order.is_none() {
                self.adorn_pg_order = Some(match self.adorn_pg_of {
                    Some(pg) => d
                        .subtree(pg)
                        .into_iter()
                        .filter(|r| self.adorn_pg.contains(r))
                        .collect(),
                    None => Vec::new(),
                });
            }
            for &r in self.adorn_pg_order.iter().flatten() {
                if d.exists(r) && seen.insert(r) {
                    raw_list.push(r);
                }
            }
        }

        let cp = CamProj::new(cam, rect);
        let mut prepared: Vec<PreparedAdorn> = Vec::with_capacity(raw_list.len());

        for (order, a) in raw_list.into_iter().enumerate() {
            let Some(class) = d.class_of(a) else { continue };
            if !boolp(d, a, "Visible", true) {
                continue;
            }
            let (target, world_center) = if class == "SelectionPartLasso" {
                let Some((origin, target)) = lasso_endpoints(d, a) else { continue };
                (AdornTarget::Lasso { origin, target }, (origin + target) * 0.5)
            } else {
                let Some((cf, size)) = adornee(d, a) else { continue };
                let center = if doc::is_a(&class, "HandleAdornment") {
                    let local = match d.prop(a, "CFrame") {
                        Some(Variant::CFrame(c)) => Xform::from_cframe(&c),
                        _ => Xform {
                            pos: Vec3::ZERO,
                            rot: Mat3::IDENTITY,
                        },
                    };
                    let rel = vec3_of(d.prop(a, "SizeRelativeOffset")).unwrap_or(Vec3::ZERO);
                    then(&Xform { pos: cf.apply(size * rel * 0.5), rot: cf.rot }, &local).pos
                } else {
                    cf.pos
                };
                (AdornTarget::Adornee { cf, size }, center)
            };

            let always_on_top = boolp(d, a, "AlwaysOnTop", false);
            let z_index = int_prop(d, a, "ZIndex", -1);
            let dist_sq = (world_center - cam.pos).length_squared();
            prepared.push(PreparedAdorn {
                adorn_ref: a,
                class: class.to_string(),
                key: SortKey {
                    always_on_top,
                    z_index,
                    dist_sq,
                    order,
                },
                target,
            });
        }

        prepared.sort_by(|a, b| cmp_sort_keys(&a.key, &b.key));

        let mut faces: Vec<FacePoly> = Vec::with_capacity(128);

        for item in prepared {
            let a = item.adorn_ref;
            let alpha = (1.0 - num(d, a, "Transparency", 0.0)).clamp(0.0, 1.0);
            let rgb = color(d, a, "Color3", DEFAULT_ADORN_RGB);
            let col = rgba(rgb, alpha);
            let mut bounds = Bounds2D::default();

            match item.target {
                AdornTarget::Lasso { origin, target } => {
                    if alpha > 0.0 {
                        if let Some((p0, p1)) = cp.project_segment(origin, target) {
                            let stroke_w = 2.5;
                            painter.line_segment([p0, p1], Stroke::new(stroke_w, col));
                            bounds.include_segment(p0, p1, stroke_w * 0.5);
                            painter.circle_filled(p0, 3.0, col);
                            painter.circle_filled(p1, 3.0, col);
                            bounds.include_circle(p0, 3.0);
                            bounds.include_circle(p1, 3.0);
                        }
                    }
                }
                AdornTarget::Adornee { cf, size } => match item.class.as_str() {
                    "Handles" => {
                        if alpha > 0.0 {
                            let faces_mask = match d.prop(a, "Faces") {
                                Some(Variant::Faces(f)) => f,
                                _ => rbx_dom_weak::types::Faces::all(),
                            };
                            use rbx_dom_weak::types::Faces as F;
                            for (flag, n) in [
                                (F::RIGHT, Vec3::X),
                                (F::LEFT, -Vec3::X),
                                (F::TOP, Vec3::Y),
                                (F::BOTTOM, -Vec3::Y),
                                (F::BACK, Vec3::Z),
                                (F::FRONT, -Vec3::Z),
                            ] {
                                if faces_mask.contains(flag) {
                                    let out_dist = (n * size).abs().max_element() * 0.5 + 2.0;
                                    let center = cf.apply(n * out_dist);
                                    draw_shaded_sphere_or_dot(
                                        center,
                                        HANDLE_R,
                                        rgb,
                                        alpha,
                                        cam,
                                        &cp,
                                        painter,
                                        &mut bounds,
                                        &mut faces,
                                    );
                                }
                            }
                        }
                    }
                    "ArcHandles" => {
                        if alpha > 0.0 {
                            let radius = (size * 0.5).length() + 2.0;
                            let axes = match d.prop(a, "Axes") {
                                Some(Variant::Axes(x)) => x,
                                _ => rbx_dom_weak::types::Axes::all(),
                            };
                            use rbx_dom_weak::types::Axes as A;
                            for (flag, u, v, spot, axis_rgb) in [
                                (A::X, Vec3::Y, Vec3::Z, Vec3::Z, [220.0 / 255.0, 30.0 / 255.0, 30.0 / 255.0]),
                                (A::Y, Vec3::X, Vec3::Z, Vec3::X, [40.0 / 255.0, 200.0 / 255.0, 40.0 / 255.0]),
                                (A::Z, Vec3::X, Vec3::Y, Vec3::Y, [40.0 / 255.0, 40.0 / 255.0, 230.0 / 255.0]),
                            ] {
                                if !axes.contains(flag) {
                                    continue;
                                }
                                let ring_col = rgba(axis_rgb, alpha);
                                draw_clipped_ring(
                                    cf.pos,
                                    cf.rot * u,
                                    cf.rot * v,
                                    radius,
                                    ARC_RING_SEGS,
                                    Stroke::new(1.5, ring_col),
                                    &cp,
                                    painter,
                                    &mut bounds,
                                );
                                draw_shaded_sphere_or_dot(
                                    cf.apply(spot * radius),
                                    HANDLE_R,
                                    axis_rgb,
                                    alpha,
                                    cam,
                                    &cp,
                                    painter,
                                    &mut bounds,
                                    &mut faces,
                                );
                                draw_shaded_sphere_or_dot(
                                    cf.apply(-spot * radius),
                                    HANDLE_R,
                                    axis_rgb,
                                    alpha,
                                    cam,
                                    &cp,
                                    painter,
                                    &mut bounds,
                                    &mut faces,
                                );
                            }
                        }
                    }
                    "SelectionBox" => {
                        let surf_alpha = (1.0 - num(d, a, "SurfaceTransparency", 1.0)).clamp(0.0, 1.0);
                        let surf_rgb = color(d, a, "SurfaceColor3", rgb);
                        let inflated = size + Vec3::splat(0.01);
                        if surf_alpha > 0.0 {
                            faces.clear();
                            push_box_faces(&mut faces, &cf, inflated, Vec3::ZERO);
                            draw_shaded_faces(&faces, surf_rgb, surf_alpha, &cp, painter, &mut bounds);
                        }
                        if alpha > 0.0 {
                            let line_thickness = num(d, a, "LineThickness", 0.15);
                            if line_thickness > 0.0 {
                                let wpp = cam.world_per_px(rect, cf.pos).max(1e-5);
                                let stroke_px = (line_thickness / wpp).clamp(1.25, 10.0);
                                let stroke = Stroke::new(stroke_px, col);
                                let h = inflated * 0.5;
                                let corners = [
                                    cf.apply(Vec3::new(-h.x, -h.y, -h.z)),
                                    cf.apply(Vec3::new(h.x, -h.y, -h.z)),
                                    cf.apply(Vec3::new(h.x, h.y, -h.z)),
                                    cf.apply(Vec3::new(-h.x, h.y, -h.z)),
                                    cf.apply(Vec3::new(-h.x, -h.y, h.z)),
                                    cf.apply(Vec3::new(h.x, -h.y, h.z)),
                                    cf.apply(Vec3::new(h.x, h.y, h.z)),
                                    cf.apply(Vec3::new(-h.x, h.y, h.z)),
                                ];
                                const EDGES: [(usize, usize); 12] = [
                                    (0, 1), (1, 2), (2, 3), (3, 0),
                                    (4, 5), (5, 6), (6, 7), (7, 4),
                                    (0, 4), (1, 5), (2, 6), (3, 7),
                                ];
                                for (i0, i1) in EDGES {
                                    if let Some((p0, p1)) = cp.project_segment(corners[i0], corners[i1]) {
                                        bounds.include_segment(p0, p1, stroke_px * 0.5);
                                        painter.line_segment([p0, p1], stroke);
                                    }
                                }
                            }
                        }
                    }
                    "SelectionSphere" => {
                        let radius = (size * 0.5).length().max(0.05);
                        let surf_alpha = (1.0 - num(d, a, "SurfaceTransparency", 1.0)).clamp(0.0, 1.0);
                        let surf_rgb = color(d, a, "SurfaceColor3", rgb);
                        if surf_alpha > 0.0 {
                            draw_shaded_sphere_or_dot(
                                cf.pos,
                                radius,
                                surf_rgb,
                                surf_alpha,
                                cam,
                                &cp,
                                painter,
                                &mut bounds,
                                &mut faces,
                            );
                        }
                        if alpha > 0.0 {
                            let stroke = Stroke::new(1.75, col);
                            let rx = cf.rot.x_axis;
                            let ry = cf.rot.y_axis;
                            let rz = cf.rot.z_axis;
                            draw_clipped_ring(cf.pos, rx, ry, radius, RING_SEGS, stroke, &cp, painter, &mut bounds);
                            draw_clipped_ring(cf.pos, rx, rz, radius, RING_SEGS, stroke, &cp, painter, &mut bounds);
                            draw_clipped_ring(cf.pos, ry, rz, radius, RING_SEGS, stroke, &cp, painter, &mut bounds);
                        }
                    }
                    _ => {
                        if alpha <= 0.0 {
                            continue;
                        }
                        let local = match d.prop(a, "CFrame") {
                            Some(Variant::CFrame(c)) => Xform::from_cframe(&c),
                            _ => Xform {
                                pos: Vec3::ZERO,
                                rot: Mat3::IDENTITY,
                            },
                        };
                        let rel = vec3_of(d.prop(a, "SizeRelativeOffset")).unwrap_or(Vec3::ZERO);
                        let base = then(&Xform { pos: cf.apply(size * rel * 0.5), rot: cf.rot }, &local);

                        match item.class.as_str() {
                            "BoxHandleAdornment" => {
                                let box_size = vec3_of(d.prop(a, "Size")).unwrap_or(Vec3::ONE);
                                faces.clear();
                                push_box_faces(&mut faces, &base, box_size, Vec3::ZERO);
                                draw_shaded_faces(&faces, rgb, alpha, &cp, painter, &mut bounds);
                            }
                            "SphereHandleAdornment" => {
                                let radius = num(d, a, "Radius", 1.0);
                                draw_shaded_sphere_or_dot(
                                    base.pos,
                                    radius,
                                    rgb,
                                    alpha,
                                    cam,
                                    &cp,
                                    painter,
                                    &mut bounds,
                                    &mut faces,
                                );
                            }
                            "CylinderHandleAdornment" => {
                                let radius = num(d, a, "Radius", 1.0);
                                let inner_radius = num(d, a, "InnerRadius", 0.0);
                                let height = num(d, a, "Height", 1.0);
                                let angle = num(d, a, "Angle", 360.0);
                                faces.clear();
                                push_cylinder_faces(&mut faces, &base, radius, inner_radius, height, angle);
                                draw_shaded_faces(&faces, rgb, alpha, &cp, painter, &mut bounds);
                            }
                            "ConeHandleAdornment" => {
                                let radius = num(d, a, "Radius", 1.0);
                                let height = num(d, a, "Height", 1.0);
                                let hollow = boolp(d, a, "Hollow", false);
                                faces.clear();
                                push_cone_faces(&mut faces, &base, radius, height, hollow);
                                draw_shaded_faces(&faces, rgb, alpha, &cp, painter, &mut bounds);
                            }
                            "PyramidHandleAdornment" => {
                                let height = num(d, a, "Height", 1.0);
                                let psize = num(d, a, "Size", 1.0);
                                let sides = int_prop(d, a, "Sides", 4).max(3) as usize;
                                faces.clear();
                                push_pyramid_faces(&mut faces, &base, psize, height, sides);
                                draw_shaded_faces(&faces, rgb, alpha, &cp, painter, &mut bounds);
                            }
                            "ImageHandleAdornment" => {
                                let (sx, sy) = match d.prop(a, "Size") {
                                    Some(Variant::Vector2(v)) => (v.x, v.y),
                                    _ => (1.0, 1.0),
                                };
                                if sx > 0.0 && sy > 0.0 {
                                    let hx = sx * 0.5;
                                    let hy = sy * 0.5;
                                    faces.clear();
                                    faces.push(FacePoly::quad(
                                        base.apply(Vec3::new(-hx, -hy, 0.0)),
                                        base.apply(Vec3::new(hx, -hy, 0.0)),
                                        base.apply(Vec3::new(hx, hy, 0.0)),
                                        base.apply(Vec3::new(-hx, hy, 0.0)),
                                        base.rot.z_axis,
                                        true,
                                    ));
                                    draw_shaded_faces(&faces, rgb, alpha, &cp, painter, &mut bounds);
                                }
                            }
                            "LineHandleAdornment" => {
                                let length = num(d, a, "Length", 5.0);
                                let thickness = num(d, a, "Thickness", 1.0).max(1.0);
                                let end = base.apply(Vec3::new(0.0, 0.0, -length));
                                if let Some((p0, p1)) = cp.project_segment(base.pos, end) {
                                    painter.line_segment([p0, p1], Stroke::new(thickness, col));
                                    bounds.include_segment(p0, p1, thickness * 0.5);
                                }
                            }
                            _ => {}
                        }
                    }
                },
            }

            if let Some(screen_rect) = bounds.finish_clipped(rect) {
                self.cache_with.adorn_screen_rects.push(screen_rect);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::types::{CFrame, Color3, Matrix3, Vector3};
    use rbx_dom_weak::InstanceBuilder;

    fn test_camera() -> Camera {
        let mut cam = Camera::default();
        cam.pos = Vec3::new(0.0, 0.0, 10.0);
        cam.yaw = 0.0;
        cam.pitch = 0.0;
        cam.basis = None;
        cam.ortho = None;
        cam.focus = Vec3::ZERO;
        cam
    }

    fn cframe_at(p: Vec3) -> CFrame {
        CFrame::new(Vector3::new(p.x, p.y, p.z), Matrix3::identity())
    }

    #[test]
    fn clip_segment_near_handles_in_front_behind_and_straddling() {
        let near = 0.1;
        // Completely in front.
        let a = Vec3::new(-1.0, 2.0, 3.0);
        let b = Vec3::new(4.0, -2.0, 5.0);
        assert_eq!(clip_segment_near(a, b, near), Some((a, b)));

        // Completely behind.
        assert_eq!(
            clip_segment_near(Vec3::new(0.0, 0.0, -2.0), Vec3::new(1.0, 1.0, 0.05), near),
            None
        );

        // Straddling: a behind, b in front.
        let a_behind = Vec3::new(0.0, 0.0, -0.9);
        let b_front = Vec3::new(10.0, 20.0, 1.1);
        let (ca, cb) = clip_segment_near(a_behind, b_front, near).expect("clipped segment");
        assert!((ca.z - near).abs() < 1e-5);
        // t = (0.1 - (-0.9)) / (1.1 - (-0.9)) = 1.0 / 2.0 = 0.5
        assert!((ca.x - 5.0).abs() < 1e-4);
        assert!((ca.y - 10.0).abs() < 1e-4);
        assert_eq!(cb, b_front);

        // Straddling: reversed order (a in front, b behind).
        let (ra, rb) = clip_segment_near(b_front, a_behind, near).expect("clipped reversed");
        assert_eq!(ra, b_front);
        assert!((rb.z - near).abs() < 1e-5);
        assert!((rb.x - 5.0).abs() < 1e-4);
    }

    #[test]
    fn clip_polygon_near_clips_quad_straddling_near_plane() {
        let near = 0.1;
        // Quad extending from z = -2.0 (behind camera) to z = 4.0 (in front).
        let quad = [
            Vec3::new(-1.0, 0.0, -2.0),
            Vec3::new(1.0, 0.0, -2.0),
            Vec3::new(1.0, 0.0, 4.0),
            Vec3::new(-1.0, 0.0, 4.0),
        ];
        let clipped = clip_polygon_near(&quad, near);
        assert_eq!(clipped.len(), 4);
        for v in &clipped {
            assert!(v.z >= near - 1e-5, "vertex behind near plane: {v:?}");
        }

        // Quad completely behind near plane -> empty.
        let behind = [
            Vec3::new(-1.0, -1.0, -3.0),
            Vec3::new(1.0, -1.0, -3.0),
            Vec3::new(1.0, 1.0, -1.0),
            Vec3::new(-1.0, 1.0, -1.0),
        ];
        assert!(clip_polygon_near(&behind, near).is_empty());
    }

    #[test]
    fn projection_matches_camera_and_prevents_behind_camera_inversion() {
        let cam = test_camera();
        let vp = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let cp = CamProj::new(&cam, vp);

        let pt = Vec3::new(1.5, -0.75, 0.0);
        let p_ours = cp.project_world(pt).expect("in-front point");
        let p_cam = cam.project(vp, pt).expect("camera project");
        assert!((p_ours.x - p_cam.x).abs() < 1e-2);
        assert!((p_ours.y - p_cam.y).abs() < 1e-2);

        // Point behind the camera (z = 15 when cam is at z = 10 looking toward -Z).
        assert!(cp.project_world(Vec3::new(0.0, 0.0, 15.0)).is_none());

        // Segment from behind camera to origin clips cleanly to finite screen coords.
        let (s0, s1) = cp
            .project_segment(Vec3::new(2.0, 0.0, 15.0), Vec3::new(0.0, 0.0, 0.0))
            .expect("straddling segment should clip and project");
        assert!(s0.x.is_finite() && s0.y.is_finite());
        assert!(s1.x.is_finite() && s1.y.is_finite());
        // Origin projects to viewport center; the clipped point at x > 0 stays on the right half.
        assert!((s1.x - 400.0).abs() < 1.0);
        assert!(s0.x > s1.x, "clipped x > 0 endpoint must not invert to the left side");
    }

    #[test]
    fn shading_varies_with_surface_normal_and_preserves_alpha() {
        let base = [0.4, 0.6, 0.9];
        let view = Vec3::Z;
        let top_lit = shade_color(base, Vec3::new(0.45, 0.80, 0.40), view, 0.5);
        let bottom_dark = shade_color(base, Vec3::new(-0.45, -0.80, -0.40), view, 0.5);
        assert!(top_lit.r() > bottom_dark.r());
        assert!(top_lit.g() > bottom_dark.g());
        assert!(top_lit.b() > bottom_dark.b());
        assert_eq!(top_lit.a(), 128);
        assert_eq!(bottom_dark.a(), 128);
    }

    #[test]
    fn sort_order_places_non_always_on_top_back_to_front_then_always_on_top_by_zindex() {
        let mut keys = vec![
            SortKey { always_on_top: true, z_index: 5, dist_sq: 10.0, order: 0 },
            SortKey { always_on_top: false, z_index: 10, dist_sq: 25.0, order: 1 },
            SortKey { always_on_top: false, z_index: 0, dist_sq: 100.0, order: 2 },
            SortKey { always_on_top: true, z_index: 1, dist_sq: 4.0, order: 3 },
            SortKey { always_on_top: true, z_index: 1, dist_sq: 50.0, order: 4 },
        ];
        keys.sort_by(cmp_sort_keys);
        let orders: Vec<usize> = keys.iter().map(|k| k.order).collect();
        // Non-AlwaysOnTop: farthest (100) then closer (25).
        // AlwaysOnTop: ZIndex 1 farthest (50) then closer (4), then ZIndex 5 (10).
        assert_eq!(orders, vec![2, 1, 4, 3, 0]);
    }

    #[test]
    fn draw_adornments_populates_adorn_screen_rects_accurately() {
        let vp = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let cam = test_camera();
        let mut d = Document::empty();
        let root = d.dom.root_ref();
        let ws = d.insert(root, InstanceBuilder::new("Workspace"));

        let part = d.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_property("CFrame", cframe_at(Vec3::ZERO))
                .with_property("Size", Vector3::new(2.0, 2.0, 2.0)),
        );
        let behind_part = d.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_property("CFrame", cframe_at(Vec3::new(0.0, 0.0, 25.0)))
                .with_property("Size", Vector3::new(2.0, 2.0, 2.0)),
        );

        // Character model for SelectionPartLasso.
        let rig = d.insert(ws, InstanceBuilder::new("Model"));
        let hrp = d.insert(
            rig,
            InstanceBuilder::new("Part")
                .with_name("HumanoidRootPart")
                .with_property("CFrame", cframe_at(Vec3::new(-3.0, 0.0, 0.0)))
                .with_property("Size", Vector3::new(2.0, 2.0, 1.0)),
        );
        let hum = d.insert(
            rig,
            InstanceBuilder::new("Humanoid").with_property("RootPart", Variant::Ref(hrp)),
        );

        let a_box = d.insert(
            ws,
            InstanceBuilder::new("BoxHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Size", Vector3::new(1.5, 1.5, 1.5))
                .with_property("Color3", Color3::new(1.0, 0.2, 0.2))
                .with_property("Visible", true),
        );
        let a_sphere = d.insert(
            ws,
            InstanceBuilder::new("SphereHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Radius", 1.0f32)
                .with_property("CFrame", cframe_at(Vec3::new(2.5, 0.0, 0.0)))
                .with_property("Visible", true),
        );
        let a_cyl = d.insert(
            ws,
            InstanceBuilder::new("CylinderHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Radius", 1.2f32)
                .with_property("InnerRadius", 0.5f32)
                .with_property("Height", 1.5f32)
                .with_property("Angle", 270.0f32)
                .with_property("CFrame", cframe_at(Vec3::new(-2.5, 1.5, 0.0)))
                .with_property("Visible", true),
        );
        let a_cone = d.insert(
            ws,
            InstanceBuilder::new("ConeHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Radius", 0.8f32)
                .with_property("Height", 1.6f32)
                .with_property("CFrame", cframe_at(Vec3::new(0.0, 2.0, 0.0)))
                .with_property("Visible", true),
        );
        let a_line = d.insert(
            ws,
            InstanceBuilder::new("LineHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Length", 4.0f32)
                .with_property("Thickness", 3.0f32)
                .with_property("Visible", true),
        );
        let a_sel_box = d.insert(
            ws,
            InstanceBuilder::new("SelectionBox")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("LineThickness", 0.15f32)
                .with_property("SurfaceTransparency", 0.5f32)
                .with_property("Visible", true),
        );
        let a_sel_sphere = d.insert(
            ws,
            InstanceBuilder::new("SelectionSphere")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("SurfaceTransparency", 0.6f32)
                .with_property("Visible", true),
        );
        let a_lasso = d.insert(
            ws,
            InstanceBuilder::new("SelectionPartLasso")
                .with_property("Humanoid", Variant::Ref(hum))
                .with_property("Part", Variant::Ref(part))
                .with_property("Visible", true),
        );
        // Should NOT produce a screen rect: Visible = false.
        let a_hidden = d.insert(
            ws,
            InstanceBuilder::new("BoxHandleAdornment")
                .with_property("Adornee", Variant::Ref(part))
                .with_property("Size", Vector3::new(2.0, 2.0, 2.0))
                .with_property("Visible", false),
        );
        // Should NOT produce a screen rect: behind camera.
        let a_behind = d.insert(
            ws,
            InstanceBuilder::new("BoxHandleAdornment")
                .with_property("Adornee", Variant::Ref(behind_part))
                .with_property("Size", Vector3::new(2.0, 2.0, 2.0))
                .with_property("Visible", true),
        );

        let mut gui = Gui::default();
        for r in [
            a_box,
            a_sphere,
            a_cyl,
            a_cone,
            a_line,
            a_sel_box,
            a_sel_sphere,
            a_lasso,
            a_hidden,
            a_behind,
        ] {
            gui.adorn_roots.insert(r);
        }

        let ctx = egui::Context::default();
        let mut store = AssetStore::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(vp);
        let mut out = ctx.run_ui(raw, |ui| {
            let painter = ui.painter().with_clip_rect(vp);
            gui.draw_adornments(ui.ctx(), &d, &cam, vp, &mut store, None, &painter);
        });
        out.textures_delta.clear();

        let rects = gui.adorn_screen_rects();
        assert_eq!(rects.len(), 8, "expected 8 visible in-front adornments, got {}", rects.len());
        for r in rects {
            assert!(vp.contains_rect(*r), "adorn rect {r:?} should be clipped to viewport {vp:?}");
            assert!(r.width() > 0.0 && r.height() > 0.0);
        }
        // Viewport center corresponds to the part at Vec3::ZERO.
        assert!(gui.adornment_at(Pos2::new(400.0, 300.0), 2.0));
    }
}
