//! The 3D viewport tab: rendering, camera input, picking, selection boxes and
//! the move / scale / rotate gizmos.

use egui::{Color32, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};
use glam::{Mat3, Mat4, Vec3};
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::ustr;

use crate::app::{Editor, Tool};
use rostudio_core::math::{snap, Xform};
use rostudio_core::mech;
use rostudio_render::render::LineVertex;
use rostudio_render::scene::{self, ScenePart};
/// Default 3D selection and hover outline colors when Studio Settings does not override them.
const DEFAULT_3D_SELECT_COLOR: Color32 = Color32::from_rgb(37, 99, 235);
const DEFAULT_3D_HOVER_COLOR: Color32 = Color32::from_rgb(179, 230, 255);

pub const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(232, 76, 61),
    Color32::from_rgb(98, 204, 92),
    Color32::from_rgb(66, 136, 240),
];
const HOVER_COLOR: Color32 = Color32::from_rgb(255, 214, 92);

/// Interactive manipulation handle on a 2D StarterGui selection overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GuiHandle {
    Move,
    Rotate,
    AnchorPoint,
    TL,
    T,
    TR,
    R,
    BR,
    B,
    BL,
    L,
}

impl GuiHandle {
    /// Returns `(dx_side, dy_side)` where `-1` drags min edge, `+1` drags max edge, and `0` leaves that axis fixed.
    fn resize_sides(self) -> (i8, i8) {
        match self {
            Self::TL => (-1, -1),
            Self::T => (0, -1),
            Self::TR => (1, -1),
            Self::R => (1, 0),
            Self::BR => (1, 1),
            Self::B => (0, 1),
            Self::BL => (-1, 1),
            Self::L => (-1, 0),
            Self::Move | Self::Rotate | Self::AnchorPoint => (0, 0),
        }
    }

    fn is_corner(self) -> bool {
        matches!(self, Self::TL | Self::TR | Self::BR | Self::BL)
    }

    fn cursor_icon(self) -> egui::CursorIcon {
        match self {
            Self::TL | Self::BR => egui::CursorIcon::ResizeNwSe,
            Self::TR | Self::BL => egui::CursorIcon::ResizeNeSw,
            Self::T | Self::B => egui::CursorIcon::ResizeVertical,
            Self::L | Self::R => egui::CursorIcon::ResizeHorizontal,
            Self::Move => egui::CursorIcon::Grab,
            Self::Rotate => egui::CursorIcon::Grabbing,
            Self::AnchorPoint => egui::CursorIcon::Crosshair,
        }
    }
}

/// Screen-space oriented bounding quad for a 2D `GuiObject`.
#[derive(Debug, Clone, Copy)]
struct OrientedBox {
    center: Pos2,
    size: Vec2,
    quad: [Pos2; 4],
    ux: Vec2,
    uy: Vec2,
}

impl OrientedBox {
    fn from_parts(center: Pos2, size: Vec2, rot_deg: f32, quad: [Pos2; 4]) -> Self {
        let top_edge = quad[1] - quad[0];
        let left_edge = quad[3] - quad[0];
        let valid_quad = top_edge.length_sq() > 1e-4 && left_edge.length_sq() > 1e-4;
        let needs_rot_rebuild = if valid_quad {
            let ux0 = top_edge.normalized();
            rot_deg.abs() > 0.05 && ux0.y.abs() < 1e-4 && ux0.x > 0.999
        } else {
            true
        };
        if needs_rot_rebuild {
            let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
            let ux = Vec2::new(cos_r, sin_r);
            let uy = Vec2::new(-sin_r, cos_r);
            let half_x = ux * (size.x * 0.5);
            let half_y = uy * (size.y * 0.5);
            let rebuilt = [
                center - half_x - half_y,
                center + half_x - half_y,
                center + half_x + half_y,
                center - half_x + half_y,
            ];
            Self { center, size, quad: rebuilt, ux, uy }
        } else {
            Self {
                center,
                size,
                quad,
                ux: top_edge.normalized(),
                uy: left_edge.normalized(),
            }
        }
    }

    fn aabb(&self) -> Rect {
        self.quad.iter().copied().fold(Rect::NOTHING, |mut acc, pt| {
            acc.extend_with(pt);
            acc
        })
    }

    fn contains(&self, p: Pos2) -> bool {
        let rel = p - self.center;
        rel.dot(self.ux).abs() <= self.size.x * 0.5 && rel.dot(self.uy).abs() <= self.size.y * 0.5
    }

    fn local_point(&self, norm: Vec2) -> Pos2 {
        self.center
            + self.ux * ((norm.x - 0.5) * self.size.x)
            + self.uy * ((norm.y - 0.5) * self.size.y)
    }

    fn to_local_norm(&self, p: Pos2) -> Vec2 {
        let rel = p - self.center;
        Vec2::new(
            rel.dot(self.ux) / self.size.x.max(1.0) + 0.5,
            rel.dot(self.uy) / self.size.y.max(1.0) + 0.5,
        )
    }

    fn handle_centers(&self) -> [(GuiHandle, Pos2); 8] {
        let [tl, tr, br, bl] = self.quad;
        let avg = |a: Pos2, b: Pos2| Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
        [
            (GuiHandle::TL, tl),
            (GuiHandle::T, avg(tl, tr)),
            (GuiHandle::TR, tr),
            (GuiHandle::R, avg(tr, br)),
            (GuiHandle::BR, br),
            (GuiHandle::B, avg(br, bl)),
            (GuiHandle::BL, bl),
            (GuiHandle::L, avg(bl, tl)),
        ]
    }

    fn rotate_lollipop(&self, viewport: Rect) -> (Pos2, Pos2) {
        let precise = gui_precise_pointer();
        let stem_len = if precise { 20.0 } else { 26.0 };
        let knob_r = if precise { 4.5 } else { 6.0 };
        let top_mid = Pos2::new(
            (self.quad[0].x + self.quad[1].x) * 0.5,
            (self.quad[0].y + self.quad[1].y) * 0.5,
        );
        let bot_mid = Pos2::new(
            (self.quad[2].x + self.quad[3].x) * 0.5,
            (self.quad[2].y + self.quad[3].y) * 0.5,
        );
        let safe = viewport.shrink(knob_r + 2.0);
        let above = top_mid - self.uy * stem_len;
        if safe.contains(above) {
            return (above, top_mid);
        }
        let below = bot_mid + self.uy * stem_len;
        if safe.contains(below) {
            return (below, bot_mid);
        }
        let clamped = Pos2::new(
            above.x.clamp(safe.left(), safe.right().max(safe.left())),
            above.y.clamp(safe.top(), safe.bottom().max(safe.top())),
        );
        (clamped, top_mid)
    }
}

#[derive(Debug, Clone, Copy)]
struct SnapGuide {
    coord: f32,
    span: (f32, f32),
    is_parent: bool,
}

#[derive(Debug, Clone)]
struct GuiMultiDragItem {
    r: Ref,
    orig_pos: rbx_dom_weak::types::UDim2,
    parent_rect: Rect,
    ui_scale: f32,
}

#[derive(Debug, Clone)]
struct GuiDragState {
    r: Ref,
    handle: GuiHandle,
    start_pointer: Pos2,
    orig_pos: rbx_dom_weak::types::UDim2,
    orig_size: rbx_dom_weak::types::UDim2,
    orig_rot: f32,
    parent_rect: Rect,
    ui_scale: f32,
    anchor: Vec2,
    orig_box: OrientedBox,
    moved: bool,
    snap_x: Option<SnapGuide>,
    snap_y: Option<SnapGuide>,
    extras: Vec<GuiMultiDragItem>,
}

thread_local! {
    static GUI_DRAG: std::cell::RefCell<Option<GuiDragState>> = const { std::cell::RefCell::new(None) };
}

fn gui_drag_active() -> bool {
    GUI_DRAG.with(|cell| cell.borrow().is_some())
}

fn gui_precise_pointer() -> bool {
    !cfg!(target_os = "android")
        || rostudio_engine::touch_input::kbm_active()
        || rostudio_core::rostudio_settings::virtual_mouse_enabled()
}

fn gui_handle_hit_radius() -> f32 {
    if gui_precise_pointer() { 9.0 } else { 18.0 }
}

fn should_init_gui_drag(pressed: bool, drag_started: bool) -> bool {
    !gui_drag_active() && (pressed || drag_started)
}

fn gui_direct_drag_rect(ob: OrientedBox, viewport: Rect, precise: bool) -> Rect {
    let hit_r = if precise { 9.0 } else { 18.0 };
    let horiz_pad = hit_r + 4.0;
    let stem_pad: f32 = hit_r + 28.0;
    // Keep the bottom margin above the floating quick-actions bar so taps on the bar pass through.
    let bar_clearance = if precise { 10.0 } else { 12.0 };
    let bb = ob.aabb();
    let (knob_pos, _) = ob.rotate_lollipop(viewport);
    let knob_under = knob_pos.y > bb.bottom();
    let pad_top = if knob_under { bar_clearance } else { stem_pad };
    let pad_bot = if knob_under { stem_pad.min(36.0) } else { bar_clearance };
    Rect::from_min_max(
        Pos2::new(bb.min.x - horiz_pad, bb.min.y - pad_top),
        Pos2::new(bb.max.x + horiz_pad, bb.max.y + pad_bot),
    )
}

fn gui_overlay_handle_at_box(
    ob: OrientedBox,
    viewport: Rect,
    pos: Pos2,
    pos_locked: bool,
    size_locked: bool,
    anchor: Vec2,
    precise: bool,
) -> Option<GuiHandle> {
    let base_r = if precise { 9.0 } else { 18.0 };
    let (knob_pos, _) = ob.rotate_lollipop(viewport);
    if (pos - knob_pos).length() <= base_r {
        return Some(GuiHandle::Rotate);
    }

    let inside = ob.contains(pos);
    let short_side = ob.size.x.min(ob.size.y);
    let inner_r = if inside {
        let cap = if precise { (short_side * 0.35).max(5.0) } else { (short_side * 0.28).max(7.0) };
        base_r.min(cap)
    } else {
        base_r
    };

    // Reserve a central drag-to-move core on small boxes so touch resize radii do not swallow moves.
    let in_move_core = !pos_locked
        && inside
        && short_side > 0.0
        && (pos - ob.center).length() <= short_side * 0.22;

    if !size_locked && !in_move_core {
        let nearest = ob
            .handle_centers()
            .into_iter()
            .map(|(h, c)| (h, (pos - c).length()))
            .filter(|(_, d)| *d <= inner_r)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((h, _)) = nearest {
            return Some(h);
        }
    }

    // Outside-corner rotation rings for precise pointer input (mouse, KBM, Virtual Mouse).
    if precise && !inside {
        for corner in ob.quad {
            let delta = pos - corner;
            let dist = delta.length();
            if dist > base_r && dist <= base_r + 14.0 {
                let outward = (corner - ob.center).normalized();
                if delta.dot(outward) > 0.0 {
                    return Some(GuiHandle::Rotate);
                }
            }
        }
    }

    // AnchorPoint handle: always active on precise pointer; on touch, require separation from center.
    let ap_pos = ob.local_point(anchor);
    let anchor_clickable = precise || (ap_pos - ob.center).length() > base_r * 0.9;
    if anchor_clickable && (pos - ap_pos).length() <= inner_r * 0.85 {
        return Some(GuiHandle::AnchorPoint);
    }

    if !pos_locked && inside {
        return Some(GuiHandle::Move);
    }
    None
}

fn fmt_udim_scale(s: f32) -> String {
    let rounded = (s * 1000.0).round() / 1000.0;
    if rounded.abs() < 1e-4 {
        return "0".to_string();
    }
    let formatted = format!("{rounded:.3}");
    formatted.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn fmt_udim2(u: rbx_dom_weak::types::UDim2) -> String {
    format!(
        "{{{}, {}}}, {{{}, {}}}",
        fmt_udim_scale(u.x.scale),
        u.x.offset,
        fmt_udim_scale(u.y.scale),
        u.y.offset
    )
}

fn apply_udim_delta(
    orig: rbx_dom_weak::types::UDim,
    delta_px: f32,
    parent_px: f32,
    ui_scale: f32,
) -> rbx_dom_weak::types::UDim {
    if orig.scale.abs() > 1e-4 && orig.offset == 0 && parent_px > 1.0 {
        rbx_dom_weak::types::UDim::new(orig.scale + delta_px / parent_px, 0)
    } else {
        let px_step = (delta_px / ui_scale.max(1e-3)).round() as i32;
        rbx_dom_weak::types::UDim::new(orig.scale, orig.offset + px_step)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handle {
    pub tool: Tool,
    pub axis: usize,
    pub sign: f32,
}

/// Live state for dragging a rigged joint or animated standalone part in the Animation Editor.
#[derive(Debug, Clone)]
struct JointDragState {
    rig_r: Ref,
    motor: Ref,
    part1_name: String,
    pivot_rot: Mat3,
    start_transform: Xform,
    current_transform: Xform,
    /// Present for standalone animated BasePart drags: `(rest_xf, start_world_xf)`.
    part_frames: Option<(Xform, Xform)>,
}

/// Live state for translating or rotating a single selected `Attachment`.
#[derive(Debug, Clone)]
struct AttachmentDragState {
    att_r: Ref,
    parent_xf: Xform,
    start_local: Xform,
    start_world: Xform,
    current_local: Xform,
}

#[derive(Debug, Clone)]
pub struct GizmoDrag {
    undo_parts: Option<Vec<(Ref, Xform, Vec3)>>,
    undo_pivots: Option<Vec<crate::part_drag::PivotSnapshot>>,
    pivots: Vec<crate::part_drag::PivotSnapshot>,
    pub handle: Handle,
    origin: Vec3,
    axes: Mat3,
    start_param: f32,
    start_angle: f32,
    last_angle: f32,
    start_pointer: Pos2,
    last_pointer: Pos2,
    world_axis: Vec3,
    ring_radius_px: f32,
    edge_on_tangent: Option<Vec2>,
    /// Accumulated screen-space turn in radians (unwrapped).
    turned: f32,
    center_px: Pos2,
    parts: Vec<(Ref, Xform, Vec3)>,
    /// The applied amount (studs or degrees) for the status readout.
    pub amount: f32,
    /// Collisions: the last amount that didn't overlap anything
    /// (`_lastGoodGeometricTransform`).
    last_good: f32,
    /// Active Animation Editor joint-space drag (updates Motor6D.Transform + live FK).
    joint_drag: Option<JointDragState>,
    /// Active Attachment gizmo drag (updates Attachment.CFrame + live Accessory sync).
    attachment_drag: Option<AttachmentDragState>,
    /// Camera snapshot at drag start so locked-camera following never feeds back into raycasts.
    start_cam: rostudio_render::camera::Camera,
}

pub fn fly_boost_at(held: f32) -> f32 {
    let ticks = held * mech::FLY_TICK_HZ;
    if ticks <= mech::FLY_RAMP_AFTER_TICKS {
        return 1.0;
    }
    (ticks / mech::FLY_RAMP_TICKS_PER_STUD).min(mech::FLY_STEP_CAP) / mech::FLY_BASE_STEP
}

/// World-space axis-aligned bounds of a part.
pub fn part_aabb(p: &ScenePart) -> (Vec3, Vec3) {
    let h = p.size * 0.5;
    let r = p.xf.rot;
    let ext = Vec3::new(
        r.x_axis.x.abs() * h.x + r.y_axis.x.abs() * h.y + r.z_axis.x.abs() * h.z,
        r.x_axis.y.abs() * h.x + r.y_axis.y.abs() * h.y + r.z_axis.y.abs() * h.z,
        r.x_axis.z.abs() * h.x + r.y_axis.z.abs() * h.y + r.z_axis.z.abs() * h.z,
    );
    (p.xf.pos - ext, p.xf.pos + ext)
}

fn box_corners(xf: &Xform, size: Vec3) -> [Vec3; 8] {
    let h = size * 0.5;
    let mut out = [Vec3::ZERO; 8];
    for (i, o) in out.iter_mut().enumerate() {
        let l = Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            if i & 4 == 0 { -h.z } else { h.z },
        );
        *o = xf.pos + xf.rot * l;
    }
    out
}

const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t - p).length()
}

/// World-space targets stay valid across mouse movements and camera changes.
#[derive(Default)]
pub(crate) struct MarqueeCentres {
    key: Option<(u64, u64)>,
    targets: Vec<(Ref, Vec3)>,
}

#[derive(Default)]
pub(crate) struct HoverPick {
    key: Option<HoverKey>,
    hit: Option<Ref>,
}

#[derive(PartialEq)]
struct HoverKey {
    doc: u64,
    journal: u64,
    rect: Rect,
    point: Pos2,
    view_proj: Mat4,
    raw: bool,
}

impl Editor {
    /// Fly speed multiplier over the base step, Studio's rule:
    /// the base step until 120 ticks held, then ticks / 240 studs, capped at 15
    /// (×30 base, reached after about 25 s).
    pub fn fly_boost(&self) -> f32 {
        fly_boost_at(self.fly_held)
    }

    /// Nearest positive hit distance along `ray` against visible scene parts (including locked).
    /// Memoizes the last query in Edit mode so repeated stationary queries return in O(1).
    pub fn ray_distance(&self, ray: &rostudio_core::math::Ray) -> Option<f32> {
        #[derive(Clone, Copy, PartialEq, Eq)]
        struct RayDistKey {
            doc: u64,
            journal: u64,
            parts_len: usize,
            origin: [u32; 3],
            dir: [u32; 3],
        }
        struct RayDistCache {
            key: RayDistKey,
            hit: Option<f32>,
        }
        thread_local! {
            static RAY_DIST_CACHE: std::cell::RefCell<Option<RayDistCache>> =
                const { std::cell::RefCell::new(None) };
        }

        let edit_mode = !self.game.is_playing();
        let key = RayDistKey {
            doc: self.game.doc.id,
            journal: self.game.doc.journal_end(),
            parts_len: self.game.scene.parts.len(),
            origin: [ray.origin.x.to_bits(), ray.origin.y.to_bits(), ray.origin.z.to_bits()],
            dir: [ray.dir.x.to_bits(), ray.dir.y.to_bits(), ray.dir.z.to_bits()],
        };
        if edit_mode {
            if let Some(cached) = RAY_DIST_CACHE.with(|slot| {
                slot.borrow().as_ref().and_then(|entry| (entry.key == key).then_some(entry.hit))
            }) {
                return cached;
            }
        }

        let mut nearest = f32::INFINITY;
        for (part, sphere) in self.game.scene.parts.iter().zip(&self.game.scene.bounds) {
            if part.draw.alpha <= 0.02 {
                continue;
            }
            let to_center = sphere.truncate() - ray.origin;
            let proj = to_center.dot(ray.dir);
            let rad = sphere.w;
            if proj < -rad || proj - rad >= nearest {
                continue;
            }
            if to_center.length_squared() - proj * proj > rad * rad {
                continue;
            }
            if let Some(dist) = ray.hit_obb(&part.xf, part.size) {
                if dist > 0.0 && dist < nearest {
                    nearest = dist;
                }
            }
        }

        let hit = nearest.is_finite().then_some(nearest);
        if edit_mode {
            RAY_DIST_CACHE.with(|slot| {
                *slot.borrow_mut() = Some(RayDistCache { key, hit });
            });
        }
        hit
    }

    pub fn pick(&self, rect: Rect, p: Pos2, raw: bool) -> Option<Ref> {
        let _p = rostudio_core::bench::scope("viewport_pick");
        let ray = self.game.cam.ray(rect, p);
        let mut best: Option<(f32, Ref)> = None;
        let mut invisible_host: Option<(f32, Ref)> = None;
        for (sp, b) in self.game.scene.parts.iter().zip(&self.game.scene.bounds) {
            if sp.locked {
                continue;
            }
            // Cheap bounding-sphere test first (with distance pruning against best visible hit).
            let oc = b.truncate() - ray.origin;
            let along = oc.dot(ray.dir);
            if along < -b.w {
                continue;
            }
            if sp.draw.alpha >= 0.02 && best.is_some_and(|(bt, _)| along - b.w >= bt) {
                continue;
            }
            if oc.length_squared() - along * along > b.w * b.w {
                continue;
            }
            if let Some(t) = ray.hit_obb(&sp.xf, sp.size) {
                // Invisible FX volumes are editor targets, independent of physics.
                // Prefer ordinary visible geometry so a large volume cannot
                // intercept every click on the scene inside it.
                let target = if sp.draw.alpha < 0.02 {
                    if !rostudio_render::effects::is_emitter_host(&self.game.doc, sp.r) { continue; }
                    &mut invisible_host
                } else {
                    &mut best
                };
                if target.is_none_or(|(bt, _)| t < bt) {
                    *target = Some((t, sp.r));
                }
            }
        }
        let r = best.or(invisible_host)?.1;
        Some(if raw { r } else { self.selection_target(r) })
    }

    fn hover_pick(&mut self, rect: Rect, point: Pos2, raw: bool) -> Option<Ref> {
        let key = HoverKey {
            doc: self.game.doc.id,
            journal: self.game.doc.journal_end(),
            rect,
            point,
            view_proj: self.game.cam.view_proj(rect),
            raw,
        };
        if self.game.is_playing() || self.hover_pick.key.as_ref() != Some(&key) {
            self.hover_pick = HoverPick { key: Some(key), hit: self.pick(rect, point, raw) };
        }
        self.hover_pick.hit
    }

    fn sync_hover_refs(&mut self, hover: Ref) {
        if !self.game.doc.exists(hover) {
            self.hover_outline_refs = (None, Vec::new());
            return;
        }
        let key = (hover, self.game.doc.id, self.game.doc.tree_revision);
        if self.hover_outline_refs.0 != Some(key) {
            let mut refs = Vec::new();
            let mut stack = vec![hover];
            while let Some(r) = stack.pop() {
                let Some(inst) = self.game.doc.dom.get_by_ref(r) else {
                    continue;
                };
                if matches!(
                    inst.class.as_str(),
                    "Bone"
                        | "KeyframeSequence"
                        | "CurveAnimation"
                        | "Keyframe"
                        | "Pose"
                        | "NumberPose"
                        | "KeyframeMarker"
                ) {
                    continue;
                }
                if self.game.scene.get(r).is_some() {
                    refs.push(r);
                }
                stack.extend_from_slice(inst.children());
            }
            self.hover_outline_refs = (Some(key), refs);
        }
    }

    /// Clicking a part inside a Model selects the outermost Model below Workspace.
    /// When the Animation Editor is open with an active rig, clicking a limb part of that rig
    /// selects the individual limb directly so it can be posed/animated with 3D gizmos.
    fn selection_target(&self, r: Ref) -> Ref {
        if self.ui.anim.accessory_open {
            if let Some(parent) = self.game.doc.dom.get_by_ref(r).map(|i| i.parent()) {
                if parent.is_some() && self.game.doc.class_of(parent).as_deref() == Some("Accessory") {
                    return r;
                }
            }
        }
        if self.ui.anim.anim_open {
            if self.is_active_rig_part(r) {
                return r;
            }
            if let Some(rig_r) = self.ui.anim.active_rig_ref() {
                if r == rig_r {
                    return r;
                }
                let mut cur = r;
                while let Some(parent) = self.game.doc.dom.get_by_ref(cur).map(|i| i.parent()) {
                    if parent == rig_r {
                        return r;
                    }
                    if parent.is_none() || parent == self.game.doc.dom.root_ref() {
                        break;
                    }
                    cur = parent;
                }
            }
        }
        let stop = self.game.doc.default_parent();
        let mut target = r;
        let mut cur = r;
        loop {
            let Some(parent) = self.game.doc.dom.get_by_ref(cur).map(|i| i.parent()) else {
                break;
            };
            if parent.is_none() || parent == stop || parent == self.game.doc.dom.root_ref() {
                break;
            }
            if self.game.doc.class_of(parent).is_some_and(|c| c == "Model") {
                target = parent;
            }
            cur = parent;
        }
        target
    }

    /// When exactly one `Attachment` is selected under a rendered parent part,
    /// returns `(attachment_ref, parent_world_xf, attachment_local_xf)`.
    fn selected_single_attachment(&self) -> Option<(Ref, Xform, Xform)> {
        let &[att_r] = self.game.doc.selection.as_slice() else {
            return None;
        };
        if self.game.doc.class_of(att_r).as_deref() != Some("Attachment") {
            return None;
        }
        let parent_r = self.game.doc.dom.get_by_ref(att_r)?.parent();
        let parent_xf = self.game.scene.get(parent_r)?.xf;
        let local_xf = match self.game.doc.prop(att_r, "CFrame") {
            Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf),
            _ => Xform { pos: Vec3::ZERO, rot: Mat3::IDENTITY },
        };
        Some((att_r, parent_xf, local_xf))
    }

    fn gizmo_frame(&self) -> Option<(Vec3, Mat3, Vec3)> {
        let parts = self.selected_parts();
        if parts.is_empty() {
            if matches!(self.tool, Tool::Move | Tool::Rotate | Tool::Transform) {
                if let Some((_, parent_xf, local_xf)) = self.selected_single_attachment() {
                    let world = rostudio_core::math::cf_mul(&parent_xf, &local_xf);
                    let rot = if self.game.local_space {
                        world.rot
                    } else {
                        Mat3::IDENTITY
                    };
                    return Some((world.pos, rot, Vec3::splat(0.35)));
                }
            }
            return None;
        }
        if self.ui.anim.anim_open
            && matches!(self.tool, Tool::Rotate | Tool::Move | Tool::Transform)
            && parts.len() == 1
        {
            if let Some((pivot_pos, pivot_rot)) = self.active_rig_joint_pivot(parts[0]) {
                let half = self
                    .game
                    .scene
                    .get(parts[0])
                    .map(|sp| sp.size * 0.5)
                    .unwrap_or(Vec3::splat(0.5));
                let axes = if self.game.local_space { pivot_rot } else { Mat3::IDENTITY };
                return Some((pivot_pos, axes, half));
            }
        }
        if self.game.doc.selection.len() == 1 {
            let sel0 = self.game.doc.selection[0];
            if self.game.doc.class_of(sel0).as_deref() == Some("Model") {
                let (mn, mx) = self.selection_bounds()?;
                let pivot = if let Some(Variant::Ref(pp)) = self.game.doc.prop(sel0, "PrimaryPart") {
                    if let Some(Variant::CFrame(cf)) = self.game.doc.prop(pp, "CFrame") {
                        let base = Xform::from_cframe(&cf);
                        let offset = match self.game.doc.prop(pp, "PivotOffset") {
                            Some(Variant::CFrame(ocf)) => Xform::from_cframe(&ocf),
                            _ => Xform { pos: Vec3::ZERO, rot: Mat3::IDENTITY },
                        };
                        Xform { pos: base.apply(offset.pos), rot: base.rot * offset.rot }
                    } else if let Some(Variant::OptionalCFrame(Some(cf))) = self.game.doc.prop(sel0, "WorldPivotData") {
                        Xform::from_cframe(&cf)
                    } else {
                        Xform { pos: (mn + mx) * 0.5, rot: Mat3::IDENTITY }
                    }
                } else if let Some(Variant::OptionalCFrame(Some(cf))) = self.game.doc.prop(sel0, "WorldPivotData") {
                    Xform::from_cframe(&cf)
                } else {
                    Xform { pos: (mn + mx) * 0.5, rot: Mat3::IDENTITY }
                };
                let half = (mx - pivot.pos).abs().max((mn - pivot.pos).abs());
                return Some((pivot.pos, if self.game.local_space { pivot.rot } else { Mat3::IDENTITY }, half));
            }
        }
        if parts.len() == 1 {
            let r = parts[0];
            let p = self.game.scene.get(r)?;
            let pivot_offset = match self.game.doc.prop(r, "PivotOffset") {
                Some(rbx_dom_weak::types::Variant::CFrame(cf)) => Xform::from_cframe(&cf),
                _ => Xform { pos: Vec3::ZERO, rot: Mat3::IDENTITY },
            };
            let pivot = rostudio_core::math::cf_mul(&p.xf, &pivot_offset);
            let rot = if self.game.local_space || self.tool == Tool::Scale {
                pivot.rot
            } else {
                Mat3::IDENTITY
            };
            return Some((pivot.pos, rot, p.size * 0.5));
        }
        if self.game.local_space {
            let p = self.game.scene.get(parts[0])?;
            return Some((p.xf.pos, p.xf.rot, p.size * 0.5));
        }
        let (mn, mx) = self.selection_bounds()?;
        Some(((mn + mx) * 0.5, Mat3::IDENTITY, (mx - mn) * 0.5))
    }

    /// Screen-space handle shapes for the active tool.
    fn handles(&self, rect: Rect) -> Vec<(Handle, Vec<Pos2>)> {
        if self.tool == Tool::Transform {
            return [Tool::Move, Tool::Scale, Tool::Rotate].into_iter()
                .flat_map(|tool| self.handles_for_tool(rect, tool)).collect();
        }
        self.handles_for_tool(rect, self.tool)
    }

    fn handles_for_tool(&self, rect: Rect, tool: Tool) -> Vec<(Handle, Vec<Pos2>)> {
        let mut out = Vec::new();
        if matches!(tool, Tool::Select | Tool::None) {
            return out;
        }
        let Some((mut origin, axes, half)) = self.gizmo_frame() else {
            return out;
        };
        let bounds = self.selection_bounds();
        if tool == Tool::Scale && bounds.is_none() && self.selected_single_attachment().is_some() {
            return out;
        }
        // Scale handles always sit on the selection bounding-box faces (never floating on an offset pivot).
        if tool == Tool::Scale {
            if let Some((mn, mx)) = bounds {
                origin = (mn + mx) * 0.5;
            }
        }
        let wpp = self.game.cam.world_per_px(rect, origin);
        for axis in 0..3 {
            let dir = axes.col(axis);
            match tool {
                Tool::Move | Tool::Scale => {
                    // Project selection AABB corners along `dir` relative to `origin` so each
                    // side gets its own extent. If an offset Model pivot lies outside the AABB
                    // on this axis, keep both Move arrows attached around the pivot dot instead
                    // of shooting one arrow 30+ studs away to the far side of the model.
                    let (neg_ext, pos_ext) = if let Some((mn, mx)) = bounds {
                        let mut pmin = f32::INFINITY;
                        let mut pmax = f32::NEG_INFINITY;
                        for ix in 0..2 {
                            for iy in 0..2 {
                                for iz in 0..2 {
                                    let corner = Vec3::new(
                                        if ix == 0 { mn.x } else { mx.x },
                                        if iy == 0 { mn.y } else { mx.y },
                                        if iz == 0 { mn.z } else { mx.z },
                                    );
                                    let proj = (corner - origin).dot(dir);
                                    pmin = pmin.min(proj);
                                    pmax = pmax.max(proj);
                                }
                            }
                        }
                        if tool == Tool::Move && (pmin > 0.0 || pmax < 0.0) {
                            (0.0, 0.0)
                        } else {
                            ((-pmin).max(0.0), pmax.max(0.0))
                        }
                    } else {
                        (half[axis], half[axis])
                    };
                    for sign in [1.0f32, -1.0] {
                        let ext = if sign > 0.0 { pos_ext } else { neg_ext };
                        let base = origin + dir * sign * (ext + 6.0 * wpp);
                        let len = if tool == Tool::Move {
                            mech::GIZMO_ARROW_PX * 0.55
                        } else {
                            24.0
                        };
                        let tip = base + dir * sign * len * wpp;
                        if let (Some(a), Some(b)) =
                            (self.game.cam.project(rect, base), self.game.cam.project(rect, tip))
                        {
                            out.push((Handle { tool, axis, sign }, vec![a, b]));
                        }
                    }
                }
                Tool::Rotate => {
                    let radius = mech::GIZMO_RING_PX * wpp;
                    let (u, v) = (axes.col((axis + 1) % 3), axes.col((axis + 2) % 3));
                    let pts: Vec<Pos2> = (0..=72)
                        .filter_map(|i| {
                            let a = i as f32 / 72.0 * std::f32::consts::TAU;
                            self.game.cam
                                .project(rect, origin + (u * a.cos() + v * a.sin()) * radius)
                        })
                        .collect();
                    if pts.len() > 2 {
                        out.push((
                            Handle {
                                tool,
                                axis,
                                sign: 1.0,
                            },
                            pts,
                        ));
                    }
                }
                Tool::Select | Tool::None | Tool::Transform => {}
            }
        }
        if tool == Tool::Rotate {
            let outer_r = mech::GIZMO_RING_PX * 1.18 * wpp;
            let view_dir = (self.game.cam.pos - origin).normalize_or(-self.game.cam.forward());
            let cam_right = self.game.cam.right();
            let u = (cam_right - view_dir * cam_right.dot(view_dir)).normalize_or(cam_right);
            let v = view_dir.cross(u).normalize_or(self.game.cam.up());
            let pts: Vec<Pos2> = (0..=72)
                .filter_map(|i| {
                    let a = i as f32 / 72.0 * std::f32::consts::TAU;
                    self.game.cam
                        .project(rect, origin + (u * a.cos() + v * a.sin()) * outer_r)
                })
                .collect();
            if pts.len() > 2 {
                out.push((
                    Handle {
                        tool,
                        axis: 3,
                        sign: 1.0,
                    },
                    pts,
                ));
            }
        }
        out
    }

    fn handle_at(&self, rect: Rect, handles: &[(Handle, Vec<Pos2>)], p: Pos2) -> Option<Handle> {
        let hit_px = if cfg!(target_os = "android") {
            22.0
        } else {
            mech::GIZMO_HIT_PX
        };
        let rotate_hit_px = if cfg!(target_os = "android") {
            30.0
        } else {
            12.0
        };
        let frame = self.gizmo_frame();
        let mut best: Option<(f32, Handle)> = None;
        for (h, pts) in handles {
            let (raw_d, score, limit) = match h.tool {
                Tool::Scale => {
                    let tip = (pts[1] - p).length() - 4.0;
                    let stem = dist_to_segment(p, pts[0], pts[1]);
                    let d = tip.min(stem);
                    (d, d, hit_px)
                }
                Tool::Rotate => {
                    if h.axis < 3 {
                        if let Some((origin, axes, _)) = frame {
                            let wpp = self.game.cam.world_per_px(rect, origin);
                            let radius = mech::GIZMO_RING_PX * wpp;
                            let view_dir = (self.game.cam.pos - origin).normalize_or(-self.game.cam.forward());
                            let (u, v) = (axes.col((h.axis + 1) % 3), axes.col((h.axis + 2) % 3));
                            let mut best_seg_raw = f32::MAX;
                            let mut best_seg_score = f32::MAX;
                            for i in 0..72 {
                                let a0 = i as f32 / 72.0 * std::f32::consts::TAU;
                                let a1 = (i + 1) as f32 / 72.0 * std::f32::consts::TAU;
                                let amid = 0.5 * (a0 + a1);
                                let w0 = origin + (u * a0.cos() + v * a0.sin()) * radius;
                                let w1 = origin + (u * a1.cos() + v * a1.sin()) * radius;
                                if let (Some(p0), Some(p1)) = (self.game.cam.project(rect, w0), self.game.cam.project(rect, w1)) {
                                    let d = dist_to_segment(p, p0, p1);
                                    let front = (u * amid.cos() + v * amid.sin()).dot(view_dir) >= -0.05;
                                    let s = d + if front { 0.0 } else { 8.0 };
                                    if d < rotate_hit_px && s < best_seg_score {
                                        best_seg_raw = d;
                                        best_seg_score = s;
                                    }
                                }
                            }
                            (best_seg_raw, best_seg_score, rotate_hit_px)
                        } else {
                            let d = pts
                                .windows(2)
                                .map(|w| dist_to_segment(p, w[0], w[1]))
                                .fold(f32::MAX, f32::min);
                            (d, d, rotate_hit_px)
                        }
                    } else {
                        let d = pts
                            .windows(2)
                            .map(|w| dist_to_segment(p, w[0], w[1]))
                            .fold(f32::MAX, f32::min);
                        (d, d, rotate_hit_px)
                    }
                }
                _ => {
                    let d = pts
                        .windows(2)
                        .map(|w| dist_to_segment(p, w[0], w[1]))
                        .fold(f32::MAX, f32::min);
                    (d, d, hit_px)
                }
            };
            if raw_d < limit && best.is_none_or(|(bd, _)| score < bd) {
                best = Some((score, *h));
            }
        }
        best.map(|b| b.1)
    }

    pub(crate) fn start_drag(&mut self, rect: Rect, handle: Handle, p: Pos2) {
        let Some((origin, axes, _)) = self.gizmo_frame() else {
            return;
        };
        let parts: Vec<(Ref, Xform, Vec3)> = self
            .selected_parts()
            .into_iter()
            .filter_map(|r| self.game.scene.get(r).map(|sp| (r, sp.xf, sp.size)))
            .collect();
        let joint_drag = if self.ui.anim.anim_open
            && matches!(handle.tool, Tool::Rotate | Tool::Move)
            && parts.len() == 1
        {
            let pivot_rot = self
                .active_rig_joint_pivot(parts[0].0)
                .map(|(_, r)| r)
                .unwrap_or(axes);
            self.begin_rig_joint_drag(parts[0].0)
                .map(|(rig_r, motor, _part1, part1_name, start_transform, part_frames)| JointDragState {
                    rig_r,
                    motor,
                    part1_name,
                    pivot_rot,
                    start_transform,
                    current_transform: start_transform,
                    part_frames,
                })
        } else {
            None
        };
        let attachment_drag = if parts.is_empty() && matches!(handle.tool, Tool::Move | Tool::Rotate) {
            self.selected_single_attachment().map(|(att_r, parent_xf, start_local)| {
                let start_world = rostudio_core::math::cf_mul(&parent_xf, &start_local);
                AttachmentDragState {
                    att_r,
                    parent_xf,
                    start_local,
                    start_world,
                    current_local: start_local,
                }
            })
        } else {
            None
        };
        let ray = self.game.cam.ray(rect, p);
        let view_dir = (self.game.cam.pos - origin).normalize_or(-self.game.cam.forward());
        let world_axis = if handle.tool == Tool::Rotate && handle.axis == 3 {
            view_dir
        } else {
            axes.col(handle.axis.min(2)).normalize_or(Vec3::Z)
        };
        let dir = world_axis * handle.sign;
        let start_param = ray.closest_on_line(origin, dir).unwrap_or(0.0);
        let center_px = self.game.cam.project(rect, origin).unwrap_or(p);
        let start_angle = (p.y - center_px.y).atan2(p.x - center_px.x);
        let ring_radius_px = if handle.tool == Tool::Rotate && handle.axis == 3 {
            mech::GIZMO_RING_PX * 1.18
        } else {
            mech::GIZMO_RING_PX
        };
        let edge_on_tangent = if handle.tool == Tool::Rotate
            && handle.axis < 3
            && world_axis.dot(view_dir).abs() < 0.22
        {
            let wpp = self.game.cam.world_per_px(rect, origin);
            let tan_world = world_axis.cross(view_dir).normalize_or(self.game.cam.right());
            let tan_px = self
                .game
                .cam
                .project(rect, origin + tan_world * (wpp * 40.0))
                .map(|tip| tip - center_px)
                .filter(|v| v.length() > 1e-3)
                .map(|v| v.normalized())
                .or_else(|| {
                    self.game
                        .cam
                        .project(rect, origin + world_axis * (wpp * 40.0))
                        .map(|tip| {
                            let ax = (tip - center_px).normalized();
                            Vec2::new(-ax.y, ax.x)
                        })
                        .filter(|v| v.length() > 1e-3)
                })
                .unwrap_or(Vec2::X);
            Some(tan_px)
        } else {
            None
        };
        self.drag = Some(GizmoDrag {
            undo_parts: None,
            undo_pivots: None,
            pivots: crate::part_drag::selected_model_pivots(&self.game.doc),
            handle,
            origin,
            axes,
            start_param,
            start_angle,
            last_angle: start_angle,
            start_pointer: p,
            last_pointer: p,
            world_axis,
            ring_radius_px,
            edge_on_tangent,
            turned: 0.0,
            center_px,
            parts,
            amount: 0.0,
            last_good: 0.0,
            joint_drag,
            attachment_drag,
            start_cam: self.game.cam.clone(),
        });
    }

    pub(crate) fn update_drag(&mut self, rect: Rect, p: Pos2, symmetric: bool, uniform: bool) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        let h = drag.handle;
        drag.last_pointer = p;
        let dir = drag.world_axis * h.sign;
        let ray = drag.start_cam.ray(rect, p);
        // The wanted amount (studs or degrees), snapped.
        let wanted = match h.tool {
            Tool::Move | Tool::Scale => {
                let Some(t) = ray.closest_on_line(drag.origin, dir) else {
                    return;
                };
                snap(t - drag.start_param, if self.game.snap_move { self.game.move_inc } else { 0.0 })
            }
            Tool::Rotate => {
                let deg = if let Some(tangent) = drag.edge_on_tangent {
                    let rad = (p - drag.start_pointer).dot(tangent) / drag.ring_radius_px.max(1.0);
                    drag.turned = rad;
                    rad.to_degrees()
                } else {
                    let a = (p.y - drag.center_px.y).atan2(p.x - drag.center_px.x);
                    let pi = std::f32::consts::PI;
                    drag.turned += (a - drag.last_angle + pi).rem_euclid(2.0 * pi) - pi;
                    drag.last_angle = a;
                    // Screen y points down, so a clockwise screen turn is a
                    // counter-clockwise turn about an axis that faces the camera.
                    let facing = drag.world_axis.dot(drag.start_cam.pos - drag.origin) > 0.0;
                    let mut deg = drag.turned.to_degrees();
                    if facing {
                        deg = -deg;
                    }
                    deg
                };
                snap(deg, if self.game.snap_rotate { self.game.rotate_inc } else { 0.0 })
            }
            Tool::Select | Tool::None | Tool::Transform => return,
        };
        drag.amount = wanted;
        if let Some(jd) = drag.joint_drag.clone() {
            let new_xf = if let Some((rest_xf, start_world)) = jd.part_frames {
                let new_world = match h.tool {
                    Tool::Rotate => {
                        let r_world = Mat3::from_axis_angle(drag.world_axis, wanted.to_radians());
                        Xform {
                            pos: drag.origin + r_world * (start_world.pos - drag.origin),
                            rot: r_world * start_world.rot,
                        }
                    }
                    Tool::Move => Xform {
                        pos: start_world.pos + drag.world_axis * (h.sign * wanted),
                        rot: start_world.rot,
                    },
                    _ => start_world,
                };
                rostudio_engine::ltypes::cf_mul(
                    &rostudio_engine::ltypes::cf_inv(&rest_xf),
                    &new_world,
                )
            } else {
                let e_axis = (jd.pivot_rot.transpose() * drag.world_axis).normalize_or(Vec3::Z);
                match h.tool {
                    Tool::Rotate => {
                        let r_local = Mat3::from_axis_angle(e_axis, wanted.to_radians());
                        Xform {
                            pos: jd.start_transform.pos,
                            rot: r_local * jd.start_transform.rot,
                        }
                    }
                    Tool::Move => Xform {
                        pos: jd.start_transform.pos + e_axis * (h.sign * wanted),
                        rot: jd.start_transform.rot,
                    },
                    _ => jd.start_transform,
                }
            };
            drag.last_good = wanted;
            if let Some(jd_mut) = drag.joint_drag.as_mut() {
                jd_mut.current_transform = new_xf;
            }
            self.apply_live_joint_transform(jd.rig_r, jd.motor, new_xf);
            return;
        }
        if let Some(ad) = drag.attachment_drag.clone() {
            let new_world = match h.tool {
                Tool::Rotate => {
                    let r_world = Mat3::from_axis_angle(drag.world_axis, wanted.to_radians());
                    Xform {
                        pos: drag.origin + r_world * (ad.start_world.pos - drag.origin),
                        rot: r_world * ad.start_world.rot,
                    }
                }
                Tool::Move => Xform {
                    pos: ad.start_world.pos + drag.world_axis * (h.sign * wanted),
                    rot: ad.start_world.rot,
                },
                _ => ad.start_world,
            };
            let new_local = rostudio_core::math::cf_mul(
                &rostudio_core::math::cf_inv(&ad.parent_xf),
                &new_world,
            );
            drag.last_good = wanted;
            if let Some(ad_mut) = drag.attachment_drag.as_mut() {
                ad_mut.current_local = new_local;
            }
            self.game.doc.set_prop_live(
                ad.att_r,
                ustr("CFrame"),
                Variant::CFrame(new_local.to_cframe()),
            );
            self.sync_accessory_from_attachment_live(ad.att_r);
            return;
        }
        let drag = drag.clone();
        let make = |d: f32| gizmo_updates(&drag, dir, d, symmetric, uniform);
        // Collisions: stop short of overlapping (TransformHandlesImplementation
        // ._safelyTransformParts / ExtrudeHandles._binarySearchForGoodPartSize).
        let amount = if self.collisions {
            let eps = if h.tool == Tool::Rotate { mech::COLLISION_EPS.to_degrees() } else { mech::COLLISION_EPS };
            let hits = |d: f32| self.overlaps_others(&make(d));
            crate::part_drag::safe_amount(drag.last_good, wanted, eps, hits)
        } else {
            wanted
        };
        if let Some(d) = self.drag.as_mut() {
            d.last_good = amount;
        }
        let updates = make(amount);
        if h.tool != Tool::Scale {
            if let (Some((_, old, _)), Some((_, new, _))) = (drag.parts.first(), updates.first()) {
                let rot = new.rot * old.rot.transpose();
                crate::part_drag::apply_model_pivots(&mut self.game.doc, &drag.pivots, Xform { pos: new.pos - rot * old.pos, rot });
            }
        }
        let part_refs: Vec<Ref> = updates.iter().map(|(r, _, _)| *r).collect();
        self.snapshot_rest_pose_for_parts(&part_refs);
        for (r, xf, size) in updates {
            self.game.doc
                .set_prop_live(r, ustr("CFrame"), Variant::CFrame(xf.to_cframe()));
            if h.tool == Tool::Scale {
                self.game.doc
                    .set_prop_live(r, ustr("Size"), Variant::Vector3(rostudio_core::math::rv3(size)));
            }
        }
        self.sync_accessory_from_handle_live(&part_refs);
    }

    pub(crate) fn duplicate_handle_drag(&mut self, map: &std::collections::HashMap<Ref, Ref>) {
        let Some(d) = self.drag.as_mut() else { return };
        d.parts.retain_mut(|(r, _, _)| {
            if let Some(copy) = map.get(r) { *r = *copy; true } else { false }
        });
        d.pivots.retain_mut(|p| { if let Some(copy) = map.get(&p.r) { p.r = *copy; true } else { false } });
        d.undo_pivots = Some(crate::part_drag::pivot_undo_baseline(&self.game.doc, &d.pivots));
        d.undo_parts = Some(d.parts.iter().filter_map(|(r, _, _)| {
            let props = &self.game.doc.dom.get_by_ref(*r)?.properties;
            let Variant::CFrame(cf) = props.get(&ustr("CFrame"))? else { return None };
            let Variant::Vector3(size) = props.get(&ustr("Size"))? else { return None };
            Some((*r, Xform::from_cframe(cf), rostudio_core::math::v3(*size)))
        }).collect());
    }

    pub(crate) fn finish_drag(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        if let Some(jd) = drag.joint_drag {
            if drag.amount.abs() > 1e-5 {
                self.commit_joint_pose_edit(jd.rig_r, &jd.part1_name, jd.current_transform);
            }
            if let Some(rend) = self.game.renderer.as_mut() {
                rend.invalidate_shadows();
            }
            self.game.lighting.refresh_lightgrid_now();
            return;
        }
        if let Some(ad) = drag.attachment_drag {
            if drag.amount.abs() > 1e-5 {
                let old_cf = Some(Variant::CFrame(ad.start_local.to_cframe()));
                let new_cf = Variant::CFrame(ad.current_local.to_cframe());
                self.game.doc.record_props(
                    "Edit Attachment",
                    vec![(ad.att_r, ustr("CFrame"), old_cf, new_cf)],
                );
                self.sync_accessory_from_attachment_live(ad.att_r);
            }
            if let Some(rend) = self.game.renderer.as_mut() {
                rend.invalidate_shadows();
            }
            self.game.lighting.refresh_lightgrid_now();
            return;
        }
        let mut changes = Vec::new();
        for (r, xf, size) in drag.undo_parts.as_ref().unwrap_or(&drag.parts) {
            let old_cf = Some(Variant::CFrame(xf.to_cframe()));
            if let Some(new_cf) = self.game
                .doc
                .dom
                .get_by_ref(*r)
                .and_then(|i| i.properties.get(&ustr("CFrame")).cloned())
            {
                changes.push((*r, ustr("CFrame"), old_cf, new_cf));
            }
            if drag.handle.tool == Tool::Scale {
                if let Some(new_size) = self.game
                    .doc
                    .dom
                    .get_by_ref(*r)
                    .and_then(|i| i.properties.get(&ustr("Size")).cloned())
                {
                    changes.push((
                        *r,
                        ustr("Size"),
                        Some(Variant::Vector3(rostudio_core::math::rv3(*size))),
                        new_size,
                    ));
                }
            }
        }
        let label = match drag.handle.tool {
            Tool::Move => "Move",
            Tool::Scale => "Resize",
            Tool::Rotate => "Rotate",
            Tool::Select | Tool::None | Tool::Transform => "Edit",
        };
        changes.extend(crate::part_drag::pivot_changes(&self.game.doc, drag.undo_pivots.as_ref().unwrap_or(&drag.pivots)));
        let moved_parts: Vec<Ref> = drag.parts.iter().map(|(r, _, _)| *r).collect();
        self.game.doc.record_props(label, changes);
        self.sync_accessory_from_handle_live(&moved_parts);
        if matches!(drag.handle.tool, Tool::Rotate | Tool::Move | Tool::Transform | Tool::Scale) {
            self.capture_3d_pose_for_parts(&moved_parts);
        }
        if let Some(rend) = self.game.renderer.as_mut() {
            rend.invalidate_shadows();
        }
        self.game.lighting.refresh_lightgrid_now();
    }

    /// Renders the 3D trackball rotate gizmo: inner translucent sphere outline,
    /// depth-sorted front/back axis arcs, outer screen-space roll ring (axis 3),
    /// and an active drag sweep wedge with degree badge.
    fn draw_rotate_gizmo(&self, painter: &egui::Painter, rect: Rect, hover_handle: Option<Handle>) {
        let active_drag = self.drag.as_ref().filter(|d| d.handle.tool == Tool::Rotate);
        let (origin, axes) = match active_drag {
            Some(d) => (d.origin, d.axes),
            None => match self.gizmo_frame() {
                Some((o, a, _)) => (o, a),
                None => return,
            },
        };
        let Some(center_px) = self.game.cam.project(rect, origin) else {
            return;
        };

        let wpp = self.game.cam.world_per_px(rect, origin);
        let to_cam = (self.game.cam.pos - origin).normalize_or(-self.game.cam.forward());
        let active_axis = active_drag.map(|d| d.handle.axis);
        let hovered_axis = hover_handle.filter(|h| h.tool == Tool::Rotate).map(|h| h.axis);

        // Translucent trackball sphere backdrop.
        painter.circle_filled(
            center_px,
            mech::GIZMO_RING_PX,
            Color32::from_rgba_unmultiplied(220, 230, 245, 14),
        );
        painter.circle_stroke(
            center_px,
            mech::GIZMO_RING_PX,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 230, 245, 36)),
        );

        let idle_w = if cfg!(target_os = "android") { 4.5 } else { 3.2 };
        let focus_w = 5.5;
        let world_r = mech::GIZMO_RING_PX * wpp;
        let halo_tint = Color32::from_rgba_unmultiplied(12, 14, 18, 175);

        let mut rear_arcs: Vec<(Pos2, Pos2, Stroke)> = Vec::with_capacity(216);
        let mut front_arcs: Vec<(Pos2, Pos2, Stroke, Option<Stroke>)> = Vec::with_capacity(216);

        const SEGMENTS: usize = 72;
        for axis in 0..3 {
            let is_active = active_axis == Some(axis);
            let is_hover = active_axis.is_none() && hovered_axis == Some(axis);
            let dimmed = active_axis.is_some() && !is_active;
            let tint = if is_active || is_hover { HOVER_COLOR } else { AXIS_COLORS[axis] };

            let rear_stroke = Stroke::new(
                if is_active || is_hover { 2.2 } else { 1.6 },
                Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), if dimmed { 30 } else { 70 }),
            );
            let (front_stroke, halo_stroke) = if dimmed {
                (
                    Stroke::new(
                        idle_w * 0.8,
                        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 45),
                    ),
                    None,
                )
            } else {
                let w = if is_active || is_hover { focus_w } else { idle_w };
                (Stroke::new(w, tint), Some(Stroke::new(w + 2.4, halo_tint)))
            };

            let u = axes.col((axis + 1) % 3);
            let v = axes.col((axis + 2) % 3);
            for i in 0..SEGMENTS {
                let a0 = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
                let a1 = ((i + 1) as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
                let (s0, c0) = a0.sin_cos();
                let (s1, c1) = a1.sin_cos();
                let p0 = self.game.cam.project(rect, origin + (u * c0 + v * s0) * world_r);
                let p1 = self.game.cam.project(rect, origin + (u * c1 + v * s1) * world_r);
                let (Some(p0), Some(p1)) = (p0, p1) else {
                    continue;
                };
                let (sm, cm) = (0.5 * (a0 + a1)).sin_cos();
                if (u * cm + v * sm).dot(to_cam) >= -0.05 {
                    front_arcs.push((p0, p1, front_stroke, halo_stroke));
                } else {
                    rear_arcs.push((p0, p1, rear_stroke));
                }
            }
        }

        for (a, b, stroke) in rear_arcs {
            painter.line_segment([a, b], stroke);
        }
        for &(a, b, _, halo) in &front_arcs {
            if let Some(h) = halo {
                painter.line_segment([a, b], h);
            }
        }
        for (a, b, stroke, _) in front_arcs {
            painter.line_segment([a, b], stroke);
        }

        // Outer view-aligned rotation ring (axis 3).
        let outer_r = mech::GIZMO_RING_PX * 1.18;
        let outer_active = active_axis == Some(3);
        let outer_hover = active_axis.is_none() && hovered_axis == Some(3);
        let outer_dimmed = active_axis.is_some() && !outer_active;
        let outer_w = if outer_active || outer_hover {
            focus_w
        } else if cfg!(target_os = "android") {
            3.2
        } else {
            2.4
        };
        let outer_col = if outer_active || outer_hover {
            HOVER_COLOR
        } else if outer_dimmed {
            Color32::from_rgba_unmultiplied(220, 224, 232, 45)
        } else {
            Color32::from_rgba_unmultiplied(228, 232, 240, 210)
        };
        if !outer_dimmed {
            painter.circle_stroke(
                center_px,
                outer_r,
                Stroke::new(outer_w + 2.2, Color32::from_rgba_unmultiplied(12, 14, 18, 165)),
            );
        }
        painter.circle_stroke(center_px, outer_r, Stroke::new(outer_w, outer_col));

        // Active drag angle sweep fan, radial indicators, and degree readout pill.
        let Some(drag) = active_drag else {
            return;
        };
        let accent = if drag.handle.axis < 3 {
            AXIS_COLORS[drag.handle.axis]
        } else {
            Color32::from_rgb(228, 232, 240)
        };
        let axis_faces_cam = drag.world_axis.dot(self.game.cam.pos - drag.origin) > 0.0;
        let raw_sweep = if drag.edge_on_tangent.is_some() || !axis_faces_cam {
            drag.amount.to_radians()
        } else {
            -drag.amount.to_radians()
        };
        let ring_r = drag.ring_radius_px;
        let clamped_sweep = raw_sweep.clamp(-std::f32::consts::TAU, std::f32::consts::TAU);
        if clamped_sweep.abs() > 1e-4 {
            let steps = ((clamped_sweep.abs() / (std::f32::consts::TAU / 48.0)).ceil() as usize).clamp(4, 64);
            let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 68);
            let mut fan = egui::Mesh::default();
            fan.vertices.push(egui::epaint::Vertex { pos: center_px, uv: Pos2::ZERO, color: fill });
            for i in 0..=steps {
                let ang = drag.start_angle + clamped_sweep * (i as f32 / steps as f32);
                fan.vertices.push(egui::epaint::Vertex {
                    pos: center_px + Vec2::angled(ang) * ring_r,
                    uv: Pos2::ZERO,
                    color: fill,
                });
            }
            for i in 1..=(steps as u32) {
                fan.indices.extend_from_slice(&[0, i, i + 1]);
            }
            painter.add(egui::Shape::mesh(fan));
        }

        let start_pt = center_px + Vec2::angled(drag.start_angle) * ring_r;
        let end_pt = center_px + Vec2::angled(drag.start_angle + raw_sweep) * ring_r;
        painter.line_segment(
            [center_px, start_pt],
            Stroke::new(1.8, Color32::from_rgba_unmultiplied(235, 240, 248, 120)),
        );
        painter.line_segment([center_px, end_pt], Stroke::new(2.5, HOVER_COLOR));
        painter.circle_filled(end_pt, 5.5, Color32::from_rgba_unmultiplied(15, 17, 22, 210));
        painter.circle_filled(end_pt, 4.0, HOVER_COLOR);

        let pal = crate::studio_ui::theme::current();
        let galley = painter.layout_no_wrap(
            format!("{:+.1}°", drag.amount),
            egui::FontId::proportional(13.0),
            pal.text,
        );
        let pad = Vec2::new(10.0, 5.0);
        let pill_sz = galley.size() + pad * 2.0;
        let safe = rect.shrink(6.0);
        let pill_origin = Pos2::new(
            (end_pt.x - pill_sz.x * 0.5).clamp(safe.min.x, (safe.max.x - pill_sz.x).max(safe.min.x)),
            (end_pt.y - 28.0 - pill_sz.y * 0.5).clamp(safe.min.y, (safe.max.y - pill_sz.y).max(safe.min.y)),
        );
        let pill = Rect::from_min_size(pill_origin, pill_sz);
        painter.rect_filled(
            pill,
            egui::CornerRadius::same(12),
            Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 232),
        );
        painter.rect_stroke(
            pill,
            egui::CornerRadius::same(12),
            Stroke::new(1.2, accent),
            egui::StrokeKind::Inside,
        );
        painter.galley(pill.min + pad, galley, pal.text);
    }

    /// Pans the Play-mode viewport upward when an Android soft keyboard covers a focused `TextBox`,
    /// keeping the focused box clear of the keyboard while publishing the keyboard rect to `UserInputService`.
    fn keyboard_pan(&mut self, ctx: &egui::Context, rect: Rect) -> Rect {
        const CLEARANCE: f32 = 8.0;
        let cover = self.keyboard_cover;
        if cover <= 0.0 || self.game.play.is_none() || !rect.is_positive() {
            self.view_pan = 0.0;
            rostudio_engine::touch_input::set_soft_keyboard(None);
            return rect;
        }
        let kb_top = ctx.viewport_rect().max.y - cover;
        let max_pan = (rect.max.y - kb_top).max(0.0);
        let top_inset = self.game.gui.input_inset.unwrap_or(mech::GUI_TOP_INSET);
        let next_pan = match self.game.gui.focus.and_then(|id| self.game.gui.layout.get(&id)) {
            Some(box_layout) => {
                let box_top = rect.min.y + top_inset + box_layout.pos[1];
                let box_bottom = box_top + box_layout.size[1];
                let needed = box_bottom + CLEARANCE - kb_top;
                let top_limit = (box_top - CLEARANCE - rect.min.y).max(0.0);
                needed.clamp(0.0, top_limit).min(max_pan)
            }
            None => self.view_pan.clamp(0.0, max_pan),
        };
        self.view_pan = next_pan;
        let shifted = rect.translate(egui::vec2(0.0, -next_pan));
        rostudio_engine::touch_input::set_soft_keyboard(Some(rostudio_engine::touch_input::SoftKeyboard {
            x: 0.0,
            y: kb_top - (shifted.min.y + top_inset),
            w: shifted.width(),
            h: cover,
        }));
        shifted
    }

    fn is_on_viewport_overlay(&self, ctx: &egui::Context, p: Pos2) -> bool {
        self.mobile_window_rects.iter().any(|r| r.contains(p))
            || self.ui.collapsed_toolbar_rects.iter().any(|r| r.contains(p))
            || self.ui.multi_client_bar_rect.is_some_and(|r| r.contains(p))
            || self.game.touch.zones.virtual_mouse_pad.is_some_and(|r| r.contains(p))
            || self.game.touch.zones.virtual_mouse_pill.is_some_and(|r| r.contains(p))
            || ctx.layer_id_at(p).is_some_and(|l| l.order != egui::Order::Background)
    }

    fn joystick_touch_blocked(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        selector: Rect,
        native_view_selector: bool,
        tid: egui::TouchId,
        pos: Pos2,
        modal_open: bool,
        context_menu_open: bool,
    ) -> bool {
        if modal_open || context_menu_open || gui_drag_active() || self.drag.is_some() {
            return true;
        }
        if self.game.touch.is_ui_touch(tid)
            || (native_view_selector && selector.contains(pos))
            || self.is_on_viewport_overlay(ctx, pos)
            || self.mobile_window_rects.iter().any(|r| r.contains(pos))
            || self.mobile_drag_rects.iter().any(|r| r.contains(pos))
            || self.plugin_widget_rects().iter().any(|(_, r)| r.contains(pos))
        {
            return true;
        }
        if self.ui.show_gui {
            if self.gui_overlay_handle_at(rect, pos).is_some() {
                return true;
            }
            let precise = gui_precise_pointer();
            if self
                .selected_gui_objects_oriented(rect)
                .iter()
                .any(|(_, ob)| gui_direct_drag_rect(*ob, rect, precise).contains(pos))
            {
                return true;
            }
            if self.touch_hits_core_gui(pos) {
                return true;
            }
        }
        if !self.plugins.is_idle() && self.plugin_touch_hits_adornment_cached(rect, pos) {
            return true;
        }
        rostudio_engine::gui::share().adorn_hot || {
            let _ch = rostudio_engine::gui::share_channel(1);
            rostudio_engine::gui::share().adorn_hot
        }
    }

    fn touch_look_start_blocked(
        &mut self,
        ctx: &egui::Context,
        rect: Rect,
        selector: Rect,
        native_view_selector: bool,
        tid: egui::TouchId,
        pos: Pos2,
        modal_open: bool,
        context_menu_open: bool,
    ) -> bool {
        if modal_open
            || context_menu_open
            || gui_drag_active()
            || self.drag.is_some()
            || self.part_drag.is_some()
            || !rect.contains(pos)
        {
            return true;
        }
        if self.game.touch.is_ui_touch(tid)
            || (native_view_selector && selector.contains(pos))
            || self.is_on_viewport_overlay(ctx, pos)
            || self.mobile_window_rects.iter().any(|r| r.contains(pos))
            || self.mobile_drag_rects.iter().any(|r| r.contains(pos))
            || self.plugin_widget_rects().iter().any(|(_, r)| r.contains(pos))
        {
            return true;
        }
        if self.ui.show_gui {
            if self.gui_overlay_handle_at(rect, pos).is_some() {
                return true;
            }
            let precise = gui_precise_pointer();
            if self
                .selected_gui_objects_oriented(rect)
                .iter()
                .any(|(_, ob)| gui_direct_drag_rect(*ob, rect, precise).contains(pos))
            {
                return true;
            }
            if self.plugin_ui.core_pointer_over_interactive_or_opaque(pos) {
                return true;
            }
        }
        if !self.game.doc.selection.is_empty()
            && !matches!(self.tool, Tool::None | Tool::Select)
        {
            let handles = self.handles(rect);
            if self.handle_at(rect, &handles, pos).is_some() {
                return true;
            }
        }
        if !self.plugins.is_idle()
            && (self.plugin_touch_hits_adornment_cached(rect, pos)
                || self.plugin_ui.has_active_adorn_interaction())
        {
            return true;
        }
        false
    }

    /// Returns true when a viewport touch or pointer coordinate lands on a visible CoreGui plugin object.
    fn touch_hits_core_gui(&self, pos: Pos2) -> bool {
        self.ui.show_gui
            && (self.plugin_ui.core_object_at(pos).is_some()
                || self.plugin_ui.core_pointer_over_interactive_or_opaque(pos))
    }

    fn has_core_world_gui_roots(&self) -> bool {
        if self.game.is_playing() || !self.ui.show_gui {
            return false;
        }
        let Some(core_gui) = self.game.doc.find_child(self.game.doc.dom.root_ref(), "CoreGui") else {
            return false;
        };
        let mut stack = vec![core_gui];
        while let Some(r) = stack.pop() {
            if let Some(inst) = self.game.doc.dom.get_by_ref(r) {
                if matches!(inst.class.as_str(), "BillboardGui" | "SurfaceGui") {
                    let enabled = !matches!(self.game.doc.prop(r, "Enabled"), Some(Variant::Bool(false)));
                    let always_on_top = matches!(self.game.doc.prop(r, "AlwaysOnTop"), Some(Variant::Bool(true)));
                    if enabled && !always_on_top {
                        return true;
                    }
                }
                stack.extend_from_slice(inst.children());
            }
        }
        false
    }

    pub fn viewport_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        // (a game TextBox typed into under the soft keyboard: the view slides up to show it)
        let rect = self.keyboard_pan(ui.ctx(), rect);
        // The part of the view on the panel (a slide takes the rest above it).
        let visible = rect.intersect(ui.clip_rect());
        self.game.viewport_rect = rect;
        rostudio_render::grass_temporal::tick(&mut self.game.cam, ui.ctx());
        self.ui.show_view_selector = rostudio_core::rostudio_settings::show_view_selector();
        let selector = Self::view_selector_rect(rect);
        let native_view_selector = self
            .builtin_tools
            .use_native(rostudio_core::rostudio_settings::BuiltinTool::ViewSelector)
            && self.ui.show_view_selector;
        let ctx = ui.ctx().clone();
        let modal_open = rostudio_engine::touch_input::is_modal_open()
            || egui::Popup::is_any_open(&ctx)
            || ctx.data(|d| d.get_temp::<bool>(egui::Id::new("rostudio_modal_open")).unwrap_or(false));
        let press_started_on_overlay = ctx
            .input(|i| i.pointer.press_origin())
            .is_some_and(|p| self.is_on_viewport_overlay(&ctx, p));
        let hover_on_overlay = ctx
            .input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()))
            .is_some_and(|p| self.is_on_viewport_overlay(&ctx, p));
        let active_viewport_drag = self.drag.is_some()
            || self.part_drag.is_some()
            || self.marquee.is_some()
            || self.game.look_grab.is_some()
            || self.game.touch.mode() == Some(rostudio_engine::touch_input::Mode::Look)
            || self.touch_look.is_tracking()
            || gui_drag_active();
        let over_selector = native_view_selector
            && !self.game.is_playing()
            && ui.input(|i| {
                i.pointer.press_origin().is_none_or(|o| selector.contains(o))
                    && i.pointer.hover_pos().is_some_and(|p| selector.contains(p))
            });
        let resp = ui.allocate_rect(
            rect,
            if over_selector || modal_open || press_started_on_overlay || (hover_on_overlay && !active_viewport_drag) {
                Sense::hover()
            } else {
                Sense::click_and_drag()
            },
        );
        let context_menu_open = resp.context_menu_opened();
        let dt = ctx.input(|i| i.unstable_dt).min(0.1);
        let vp_input = rostudio_core::bench::scope("vp_input");

        if !self.game.is_playing() && self.game.cam.advance_view(dt) { ctx.request_repaint(); }

        // ---------------------------------------------------------- camera
        let (scroll, alt, ctrl, shift, delta) = ctx.input(|i| {
            (
                i.smooth_scroll_delta.y,
                i.modifiers.alt,
                i.modifiers.command,
                i.modifiers.shift,
                i.pointer.delta(),
            )
        });
        let _ = scroll;
        // While playing (the client's view), the mouse and keys belong to the
        // game: its camera scripts turn and zoom the view.
        if !self.game.is_playing() {
            self.sync_locked_camera();
        }
        let driving = self.game.play_game_input();
        let ui_scrolling = self.game.touch.is_scroll_from_ui();
        let ui_pointer = self.game.touch.has_ui_pointer();
        let notches = if ui_scrolling { 0.0 } else { crate::game_view::wheel_notches(&ctx) };
        if !driving && (self.game.game_grab.is_some() || self.game.game_cursor_hidden) {
            self.game.release_game_mouse(&ctx);
        }
        if driving {
            let (game_delta, game_notches) = if modal_open || press_started_on_overlay || ui_pointer || ui_scrolling {
                (Vec2::ZERO, 0.0)
            } else {
                (delta, notches)
            };
            self.game.update_game_mouse(&ctx, &resp, game_delta, game_notches);
        } else if !modal_open && !press_started_on_overlay && !hover_on_overlay && !context_menu_open && !over_selector && !ui_pointer && !(self.ui.show_gui && resp.hover_pos().is_some_and(|p| self.plugin_ui.core_sinks_wheel_at(p))) && resp.hovered() && notches != 0.0 {
            if let Some(p) = resp.hover_pos() {
                let ray = self.game.cam.ray(rect, p);
                let hit = if self.harness.selftest.is_some() {
                    self.ray_distance(&ray)
                } else {
                    None
                };
                self.game.cam.zoom_toward(ray.dir, notches, shift, &crate::studio_settings::camera_prefs());
                if self.harness.selftest.is_some() {
                    self.last_zoom = Some((ray.dir, hit));
                }
            }
        }
        let mut look_grab_rotated = false;
        if (modal_open || press_started_on_overlay) && self.game.look_grab.is_some() {
            let _ = self.game.update_look_grab(&ctx, &resp, Vec2::ZERO);
        }
        let touch_mode_is_look = self.game.touch.mode() == Some(rostudio_engine::touch_input::Mode::Look);
        if !driving && !modal_open && !press_started_on_overlay && !ui_pointer && !ui_scrolling && (!hover_on_overlay || self.game.look_grab.is_some() || touch_mode_is_look) && (!over_selector || self.game.look_grab.is_some() || touch_mode_is_look) {
            // Camera look (mouse RMB drag, virtual mouse RMB drag, and Android touch Mode::Look)
            // must ALWAYS remain available even while a plugin like Eclipse Animator is active.
            let cam_prefs = crate::studio_settings::camera_prefs();
            let active_pointer_pos = ctx.input(|inp| {
                inp.pointer
                    .press_origin()
                    .or_else(|| inp.pointer.interact_pos())
                    .or_else(|| inp.pointer.hover_pos())
            });
            let blocked_by_core_gui = self.game.look_grab.is_none()
                && self.ui.show_gui
                && active_pointer_pos
                    .is_some_and(|pos| self.plugin_ui.core_pointer_over_interactive_or_opaque(pos));
            if self.game.look_grab.is_some() || !blocked_by_core_gui {
                if let Some(look_delta) = self.game.update_look_grab(&ctx, &resp, delta) {
                    let touch_scale = if self.game.touch.mode()
                        == Some(rostudio_engine::touch_input::Mode::Look)
                    {
                        self.joystick_config.clamped().look_sensitivity
                    } else {
                        1.0
                    };
                    if look_delta.length_sq() > 0.0 {
                        self.game.cam.rotate(
                            look_delta.x * touch_scale,
                            look_delta.y * touch_scale,
                            &cam_prefs,
                        );
                        look_grab_rotated = true;
                    }
                }
            }
            if resp.dragged_by(PointerButton::Middle) && !self.game.cam.locked {
                self.game.cam.pan(delta.x, delta.y, &cam_prefs);
            }
            if alt && resp.dragged_by(PointerButton::Primary) && self.drag.is_none() && !blocked_by_core_gui {
                self.game.cam.orbit(delta.x, delta.y, &cam_prefs);
            }
        }
        // Editor virtual joystick (left side) & right-side touch camera rotation (Edit mode only).
        self.joystick_config.enabled = rostudio_core::rostudio_settings::joystick_enabled();
        let joystick_cfg = self.joystick_config;
        let anim_split_active = self.ui.anim.anim_open && self.ui.anim.split_view;
        let editing_gui = gui_drag_active() || self.is_editing_2d_gui();
        let show_joystick = !driving && !anim_split_active && !editing_gui && joystick_cfg.enabled && !rostudio_engine::touch_input::kbm_active();
        if self.editor_joystick.update_fade(show_joystick, dt) {
            ctx.request_repaint();
        }
        let joystick_zone = show_joystick.then(|| crate::editor_joystick::joystick_rect(rect, &joystick_cfg));
        let camera_joystick_zone = (show_joystick && joystick_cfg.camera_joystick_enabled)
            .then(|| crate::editor_joystick::camera_joystick_rect(rect, &joystick_cfg))
            .filter(|r| r.is_positive());
        if driving || editing_gui || modal_open || self.editor_joystick.show_customizer {
            self.editor_joystick.reset();
            self.touch_look.reset();
        } else {
            if let Some(active_id) = self.editor_joystick.active_touch() {
                if !self.game.touch.is_touch_active(active_id) {
                    self.editor_joystick.reset_move();
                }
            }
            if let Some(cam_id) = self.editor_joystick.camera_active_touch() {
                if !self.game.touch.is_touch_active(cam_id) {
                    self.editor_joystick.reset_camera();
                }
            }
            if let Some(look_id) = self.touch_look.active_touch() {
                if !self.game.touch.is_touch_active(look_id) {
                    self.touch_look.reset();
                }
            }
            let touch_events: Vec<(egui::TouchId, egui::TouchPhase, Pos2)> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|ev| match ev {
                        egui::Event::Touch { id, phase, pos, .. } => Some((*id, *phase, *pos)),
                        _ => None,
                    })
                    .collect()
            });
            if show_joystick {
                for &(tid, phase, pos) in &touch_events {
                    let owns_joy = self.editor_joystick.owns_touch(tid);
                    if !owns_joy
                        && (self.touch_look.owns_touch(tid)
                            || self.joystick_touch_blocked(
                                &ctx,
                                rect,
                                selector,
                                native_view_selector,
                                tid,
                                pos,
                                modal_open,
                                context_menu_open,
                            ))
                    {
                        continue;
                    }
                    let _ = self.editor_joystick.handle_touch(tid, phase, pos, rect, driving, &joystick_cfg);
                }
            } else {
                self.editor_joystick.reset();
            }
            let joystick_touch_count = usize::from(self.editor_joystick.active_touch().is_some())
                + usize::from(self.editor_joystick.camera_active_touch().is_some());
            let non_joystick_vp_touches = ctx
                .input(|i| i.multi_touch())
                .map_or(0, |mt| mt.num_touches)
                .saturating_sub(joystick_touch_count);
            if self.drag.is_some()
                || self.part_drag.is_some()
                || gui_drag_active()
                || self.plugin_ui.has_active_adorn_interaction()
            {
                self.touch_look.reset();
            }
            let mut touch_look_delta = glam::Vec2::ZERO;
            for &(tid, phase, pos) in &touch_events {
                if self.editor_joystick.owns_touch(tid) {
                    continue;
                }
                let owns_look = self.touch_look.owns_touch(tid);
                if !owns_look {
                    if phase != egui::TouchPhase::Start
                        || self.touch_look.is_tracking()
                        || self.touch_look_start_blocked(
                            &ctx,
                            rect,
                            selector,
                            native_view_selector,
                            tid,
                            pos,
                            modal_open,
                            context_menu_open,
                        )
                    {
                        continue;
                    }
                }
                touch_look_delta += self.touch_look.handle_touch(
                    tid,
                    phase,
                    pos,
                    rect,
                    driving,
                    non_joystick_vp_touches,
                    &joystick_cfg,
                );
            }
            let other_drag_active = self.drag.is_some()
                || self.part_drag.is_some()
                || self.marquee.is_some()
                || gui_drag_active()
                || self.plugin_ui.has_active_adorn_interaction();
            let touch_mode = self.game.touch.mode();
            let waiting_single_finger_gizmo = !self.editor_joystick.is_active()
                && matches!(
                    touch_mode,
                    Some(rostudio_engine::touch_input::Mode::Pending)
                        | Some(rostudio_engine::touch_input::Mode::Press)
                )
                && (self.game.touch.zones.handle_hover
                    || self.game.touch.zones.plugin_exclusive_mouse
                    || touch_mode == Some(rostudio_engine::touch_input::Mode::Pending));
            if touch_look_delta != glam::Vec2::ZERO
                && !look_grab_rotated
                && !self.game.touch.rotation_locked()
                && !other_drag_active
                && !waiting_single_finger_gizmo
            {
                if self.touch_look.apply_to_camera(&mut self.game.cam, touch_look_delta) {
                    ctx.request_repaint();
                }
            }
            let window_unfocused = ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(false)))
            });
            if show_joystick && self.editor_joystick.tick_hold_to_hide(&ctx, window_unfocused) {
                self.joystick_config.enabled = false;
                rostudio_core::rostudio_settings::set_joystick_enabled(false);
                self.info("On-screen joystick hidden. Re-enable it in View menu or Studio Settings.");
            }
            if self.editor_joystick.apply_to_camera(
                &mut self.game.cam,
                dt,
                crate::studio_settings::camera_prefs().fly_speed,
                driving,
                &joystick_cfg,
            ) {
                ctx.request_repaint();
            }
            if self.editor_joystick.apply_camera_joystick(
                &mut self.game.cam,
                dt,
                driving,
                &joystick_cfg,
            ) {
                ctx.request_repaint();
            }
        }
        let joystick_or_look_busy = self.editor_joystick.is_active()
            || self.editor_joystick.show_customizer
            || self.touch_look.is_rotating()
            || self.touch_look.take_consumed_tap();

        // Two fingers on the view (touch screens): a pinch zooms toward the
        // fingers (the game's camera through its wheel while playing) and
        // moving both pans, as the middle button does.
        if !modal_open && !press_started_on_overlay && !self.editor_joystick.is_active() && !self.game.touch.any_ui_touch() && !ui_scrolling {
        if let Some(mt) = ctx.input(|i| i.multi_touch()) {
            let on_view = rect.contains(mt.center_pos) && !self.is_on_viewport_overlay(&ctx, mt.center_pos);
            if on_view && mt.num_touches >= 2 {
                self.touch_look.on_multi_touch(mt.num_touches);
            }
            if on_view && mt.num_touches == 2 {
                let notches = mt.zoom_delta.max(1e-3).ln() / std::f32::consts::LN_2 * mech::PINCH_NOTCHES_PER_DOUBLING;
                if driving {
                    if let Some(s) = self.game.play.as_mut() {
                        s.wheel += notches * mech::WHEEL_INPUT_PER_NOTCH;
                    }
                } else {
                    let prefs = crate::studio_settings::camera_prefs();
                    if self.game.cam.locked {
                        if (mt.zoom_delta - 1.0).abs() > 1e-4 {
                            self.game.cam.orbit_zoom(mt.zoom_delta);
                        }
                    } else {
                        if notches.abs() > 1e-4 {
                            let ray = self.game.cam.ray(rect, mt.center_pos);
                            let hit = if self.harness.selftest.is_some() {
                                self.ray_distance(&ray)
                            } else {
                                None
                            };
                            self.game.cam.zoom_toward(ray.dir, notches, shift, &prefs);
                            if self.harness.selftest.is_some() {
                                self.last_zoom = Some((ray.dir, hit));
                            }
                        }
                        let t = mt.translation_delta;
                        if t != Vec2::ZERO {
                            self.game.cam.pan(t.x, t.y, &prefs);
                        }
                    }
                }
                ctx.request_repaint();
            }
        }
        }
        // WASD / Q / E fly the camera wherever the mouse is (Studio), except
        // while a text field or the script editor has the keyboard, a game
        // TextBox is focused, the game has the input (Play), or Ctrl is held.
        let keyboard_ok = !driving
            && !modal_open
            && !context_menu_open
            && !ctx.egui_wants_keyboard_input()
            && self.game.gui.focus.is_none()
            && !self.plugin_ui.has_text_focus()
            && self.ui.insert_popup.is_none()
            && self.explorer.renaming.is_none()
            && !ctrl;
        let dt = self.game.fixed_dt.unwrap_or(dt);
        let mut moving = false;
        if keyboard_ok && !self.game.cam.locked {
            let mut dir = Vec3::ZERO;
            use egui::Key;
            if self.game.phys.down(Key::W) {
                dir.z += 1.0;
            }
            if self.game.phys.down(Key::S) {
                dir.z -= 1.0;
            }
            if self.game.phys.down(Key::D) {
                dir.x += 1.0;
            }
            if self.game.phys.down(Key::A) {
                dir.x -= 1.0;
            }
            if self.game.phys.down(Key::E) {
                dir.y += 1.0;
            }
            if self.game.phys.down(Key::Q) {
                dir.y -= 1.0;
            }
            if dir != Vec3::ZERO {
                moving = true;
                self.game.cam.fly(dir, dt, shift, self.fly_boost(), &crate::studio_settings::camera_prefs());
                ctx.request_repaint();
            }
        }
        // Holding movement keys ramps the speed up. Studio clears its hold
        // counter as soon as no movement key is down, and while Shift is held
        //.
        if moving && !shift {
            self.fly_held += dt;
            self.fly_idle = 0.0;
        } else {
            self.fly_idle += dt;
            self.fly_held = 0.0;
        }

        drop(vp_input);
        // ---------------------------------------------------------- render
        let vf_snaps = rostudio_engine::gui::vf_snap_pending();
        {
            let _s = rostudio_core::bench::scope("vp_scene_sync");
            self.game.sync_scene_if_needed();
            if !self.game.is_playing() {
                self.sync_locked_camera();
            }
            // The parts of the ViewportFrames the GUI drew last frame
            // (plus Toolbox detail previews, plugin widgets, and pending
            // ViewportFrame:CaptureSnapshotAsync requests).
            let hide_editor_vf = self.game.is_playing() && self.ui.play_full && !self.play_full_exit;
            self.toolbox_vf = if !hide_editor_vf
                && self
                    .builtin_tools
                    .use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox)
            {
                self.toolbox.preview.frames(&mut self.game.doc)
            } else {
                Default::default()
            };
            let mut roots = self.game.gui.viewport_frames().clone();
            roots.extend(self.toolbox_vf.keys().copied());
            if !hide_editor_vf {
                self.plugin_ui.collect_viewport_frames(&mut roots);
            }
            for &(_, vf) in &vf_snaps {
                roots.insert(vf);
            }
            if !roots.is_empty() || !self.game.vf_scene.parts.is_empty() {
                self.game.vf_scene.set_viewport_frames(&self.game.doc, &roots);
                self.game.vf_scene.sync(&mut self.game.doc);
            }
        }
        let vp_pick = rostudio_core::bench::scope("vp_pick");
        let pointer = resp
            .hover_pos()
            .or_else(|| {
                (self.drag.is_some() || gui_drag_active())
                    .then(|| ctx.input(|i| i.pointer.primary_down().then(|| i.pointer.interact_pos()).flatten()))
                    .flatten()
            })
            .or_else(|| {
                if self.plugins.is_idle() {
                    return None;
                }
                ctx.input(|i| {
                    let primary_press_pos = i.events.iter().find_map(|e| match e {
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            ..
                        } if rect.contains(*pos) => Some(*pos),
                        _ => None,
                    });
                    let interact_pos = if self.plugin_ui.view_buttons[0]
                        || i.pointer.any_down()
                        || i.pointer.any_pressed()
                        || i.pointer.any_released()
                    {
                        i.pointer.interact_pos()
                    } else {
                        None
                    };
                    let event_pos = i.events.iter().rev().find_map(|e| match e {
                        egui::Event::PointerButton { pos, .. } => Some(*pos),
                        egui::Event::Touch { pos, .. } => Some(*pos),
                        _ => None,
                    });
                    primary_press_pos
                        .or(interact_pos)
                        .or(event_pos)
                        .filter(|p| rect.contains(*p))
                })
            });
        let terrain_tool_owns_pointer = !self.game.is_playing()
            && !modal_open
            && !alt
            && self
                .builtin_tools
                .use_native(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor)
            && self
                .terrain_ed
                .tool
                .is_some_and(|t| t != crate::terrain_editor::Tool::Clear);
        let plugin_owns_viewport = !driving && self.plugins.active_plugin_exclusive_mouse();
        if plugin_owns_viewport {
            self.marquee = None;
            self.drag = None;
            self.part_drag = None;
        }
        let plugin_adorn_shared = !driving && (rostudio_engine::gui::share().adorn_hot || {
            let _ch = rostudio_engine::gui::share_channel(1);
            rostudio_engine::gui::share().adorn_hot
        });
        let plugin_adorn_hovered = !driving
            && !self.plugins.is_idle()
            && pointer.is_some_and(|p| self.plugin_touch_hits_adornment_cached(rect, p));
        let plugin_adorn_active = plugin_adorn_shared || plugin_adorn_hovered;
        let plugin_adorn_yields = plugin_adorn_active
            && self.drag.is_none()
            && self.part_drag.is_none()
            && self.marquee.is_none();
        let pre_interaction_rev = self.game.doc.revision;
        let pre_interaction_cam = (self.game.cam.pos, self.game.cam.yaw, self.game.cam.pitch);
        let camera_moving = self.game.look_grab.is_some()
            || resp.dragged_by(PointerButton::Middle)
            || (alt && resp.dragged_by(PointerButton::Primary))
            || moving
            || self.editor_joystick.is_active()
            || self.touch_look.is_rotating()
            || self.game.touch.mode().is_some_and(|m| {
                matches!(
                    m,
                    rostudio_engine::touch_input::Mode::Look
                        | rostudio_engine::touch_input::Mode::Multi
                )
            })
            || ctx.input(|i| i.multi_touch().is_some());
        let handles_computed = !camera_moving && !gui_drag_active() && !plugin_owns_viewport && !plugin_adorn_yields && !terrain_tool_owns_pointer && (pointer.is_some() || resp.drag_started_by(PointerButton::Primary));
        let handles = if handles_computed {
            self.handles(rect)
        } else {
            Vec::new()
        };
        let hover_handle = if !camera_moving && !plugin_adorn_yields && self.drag.is_none() {
            pointer.and_then(|p| self.handle_at(rect, &handles, p))
        } else {
            None
        };
        // Where fingers land this frame (src/touch_input.rs): the view, the
        // movement stick and jump button while the game has the input, a
        // handle under the pointer (dragged at once, no hold).
        let mut core_direct_drag: Option<Vec<egui::Rect>> = None;
        {
            // With touch identity the game has the fingers on the view
            // (its own thumbstick and jump button, its GUIs' touch events:
            // play_game.rs "Fingers in Play"); the in-game menu is egui's.
            let egui_menu_open = self.game.play.as_ref().is_some_and(|s| s.game.menu_open);
            let core_menu_open = rostudio_engine::gui::share().core_menu_open;
            let game = driving && !egui_menu_open && rostudio_engine::touch_input::game_touch();
            // The open menu covers the view: no stick or jump button under
            // it, and its fingers are the chrome's (a finger that moves
            // scrolls its page, as a ScrollingFrame; a tap clicks), not the
            // view's right-button look.
            let (stick, jump) = if driving
                && !game
                && !egui_menu_open
                && !core_menu_open
                && !rostudio_engine::touch_input::kbm_active()
            {
                rostudio_engine::touch_input::play_zones(rect)
            } else {
                (None, None)
            };
            // The editor's widgets over the view are this frame's: game_viewport
            // (the top bar's buttons, the hotbar, the chat box) and the Stop
            // button of a filled screen (app.rs play_stop_button) add theirs
            // after this, and the touch layer reads them with the next frame's
            // fingers. (Carrying the last frame's list over kept every frame's
            // rects for the whole session: a few more each frame, never dropped.)
            let mut ui = Vec::with_capacity(
                (if game { 8 } else { 0 })
                    + usize::from(joystick_zone.is_some())
                    + usize::from(camera_joystick_zone.is_some())
                    + if driving { self.mobile_window_rects.len() } else { self.ui.collapsed_toolbar_rects.len() },
            );
            if let Some(jr) = joystick_zone {
                ui.push(jr);
            }
            if let Some(cjr) = camera_joystick_zone {
                ui.push(cjr);
            }
            ui.extend_from_slice(&self.mobile_window_rects);
            if !driving {
                ui.extend_from_slice(&self.ui.collapsed_toolbar_rects);
            }
            let mut direct_drag = std::mem::take(&mut self.game.touch.zones.direct_drag);
            if !driving {
                direct_drag.extend_from_slice(&self.mobile_drag_rects);
                let modal_drags = ctx.data(|d| {
                    d.get_temp::<Vec<egui::Rect>>(egui::Id::new("rostudio_modal_direct_drag"))
                        .unwrap_or_default()
                });
                direct_drag.extend(modal_drags);
                if !modal_open {
                    if native_view_selector {
                        direct_drag.push(selector);
                    }
                    let vp_area = (visible.width() * visible.height()).max(1.0);
                    if self.ui.show_gui && !self.clean_view {
                        direct_drag.extend(
                            self.game
                                .gui
                                .edit_selectable_rects(visible)
                                .into_iter()
                                .filter(|r| (r.width() * r.height()) <= vp_area * 0.75),
                        );
                    }
                    if self.ui.show_gui && !self.plugins.is_idle() {
                        let rects = self.plugin_ui.core_direct_drag_rects(visible);
                        direct_drag.extend(
                            rects
                                .iter()
                                .copied()
                                .filter(|r| (r.width() * r.height()) <= vp_area * 0.75),
                        );
                        core_direct_drag = Some(rects);
                    }
                    if !self.plugins.is_idle() {
                        direct_drag.extend(
                            self.plugin_ui
                                .core_adorn_screen_rects()
                                .iter()
                                .filter_map(|r| {
                                    let expanded = r.expand(14.0).intersect(visible);
                                    (expanded.is_positive()
                                        && (expanded.width() * expanded.height()) <= vp_area * 0.35)
                                        .then_some(expanded)
                                }),
                        );
                    }
                    let sel_guis = self.selected_gui_objects_oriented(rect);
                    if !sel_guis.is_empty() {
                        let precise = gui_precise_pointer();
                        let side_pad = gui_handle_hit_radius() + 4.0;
                        let bar_safe_pad = if precise { 10.0 } else { 12.0 };
                        let mut group = Rect::NOTHING;
                        for (_, ob) in &sel_guis {
                            group = group.union(ob.aabb());
                            direct_drag.push(gui_direct_drag_rect(*ob, rect, precise));
                        }
                        if sel_guis.len() > 1 && group.is_positive() {
                            direct_drag.push(Rect::from_min_max(
                                Pos2::new(group.min.x - side_pad, group.min.y - side_pad),
                                Pos2::new(group.max.x + side_pad, group.max.y + bar_safe_pad),
                            ));
                        }
                    }
                    // Note: do NOT push a giant bounding box around Rotate/Transform gizmos
                    // into `direct_drag`. Doing so marks the center of a mobile viewport as
                    // `TouchOwner::Ui` (blocking 1-finger camera look and 2-finger pinch/pan
                    // while posing rigs in RuANIMATOR). Actual gizmo ring/arrow drags are
                    // already routed via precise `hover_handle` -> `Zones::handle_hover`.
                }
            } else {
                direct_drag.clear();
            }
            let core_scroll = if !driving && !modal_open && self.ui.show_gui && !self.plugins.is_idle() {
                let vp_area = (visible.width() * visible.height()).max(1.0);
                self.plugin_ui
                    .core_scrolling_frame_rects(visible)
                    .into_iter()
                    .filter(|r| (r.width() * r.height()) <= vp_area * 0.75)
                    .collect()
            } else {
                Vec::new()
            };
            self.game.touch.zones = rostudio_engine::touch_input::Zones {
                viewport: if egui_menu_open || (core_menu_open && !game) { egui::Rect::NOTHING } else { visible },
                playing: driving,
                game,
                ui,
                direct_drag,
                core_scroll,
                stick,
                jump,
                handle_hover: hover_handle.is_some()
                    || self.drag.is_some()
                    || gui_drag_active()
                    || rostudio_engine::gui::share().adorn_hot
                    || self.plugin_ui.has_active_adorn_interaction()
                    || (!driving
                        && !camera_moving
                        && self.ui.show_gui
                        && pointer.is_some_and(|p| self.gui_overlay_handle_at(rect, p).is_some()))
                    || (!driving
                        && !camera_moving
                        && self.ui.show_gui
                        && pointer.is_some_and(|p| self.plugin_ui.core_pointer_over_interactive_or_opaque(p)))
                    || (!driving
                        && !camera_moving
                        && !self.plugins.is_idle()
                        && (!self.virtual_mouse.has_active_touch()
                            || ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_pressed()))
                        && pointer.is_some_and(|p| self.plugin_touch_hits_adornment_cached(rect, p))),
                joystick: joystick_zone,
                joystick_touch: self.editor_joystick.active_touch(),
                plugin_exclusive_mouse: !driving
                    && self.plugins.active_plugin_exclusive_mouse()
                    && pointer.is_some_and(|p| self.plugin_touch_hits_3d_target(rect, p)),
                virtual_mouse_pad: self.game.touch.zones.virtual_mouse_pad,
                virtual_mouse_pill: self.game.touch.zones.virtual_mouse_pill,
                frame: self.game.frame_no,
            };
            let mut vm_blocked = Vec::with_capacity(
                self.game.touch.zones.ui.len()
                    + self.game.touch.zones.direct_drag.len()
                    + self.game.touch.zones.core_scroll.len()
                    + core_direct_drag.as_ref().map_or(0, Vec::len),
            );
            vm_blocked.extend_from_slice(&self.game.touch.zones.ui);
            vm_blocked.extend_from_slice(&self.game.touch.zones.direct_drag);
            vm_blocked.extend_from_slice(&self.game.touch.zones.core_scroll);
            if let Some(rects) = &core_direct_drag {
                vm_blocked.extend_from_slice(rects);
            }
            let vm_vp = self.game.touch.zones.viewport;
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new("rostudio_vm_viewport_zones"), (vm_vp, vm_blocked));
            });
        }
        // (No hover outline while playing the game, as in Studio.)
        let in_play = self.game
            .play
            .as_ref()
            .is_some_and(|p| p.mode == rostudio_engine::runtime::RunMode::Play);

        let pointer_on_joystick = pointer.is_some_and(|p| {
            joystick_zone.is_some_and(|jr| jr.contains(p))
                || camera_joystick_zone.is_some_and(|cjr| cjr.contains(p))
        });
        let press_started_on_joystick = ctx
            .input(|i| i.pointer.press_origin())
            .is_some_and(|orig| {
                joystick_zone.is_some_and(|jr| jr.contains(orig))
                    || camera_joystick_zone.is_some_and(|cjr| cjr.contains(orig))
            });
        let sep_dragged = ctx.data(|d| d.get_temp::<bool>(egui::Id::new("egui_dock_separator_dragged")).unwrap_or(false));
        let pointer_on_mobile_win = pointer.is_some_and(|p| self.mobile_window_rects.iter().any(|r| r.contains(p)));
        let pointer_on_overlay = pointer.is_some_and(|p| self.is_on_viewport_overlay(&ctx, p));
        self.hover = if !sep_dragged && !camera_moving
            && hover_handle.is_none()
            && self.drag.is_none()
            && self.marquee.is_none()
            && !in_play
            && !terrain_tool_owns_pointer
            && !modal_open
            && !press_started_on_overlay
            && !pointer_on_overlay
            && !self.clean_view
            && self.tool != Tool::None
            && self.plugins.active_plugin().is_none()
            && !plugin_adorn_active
            && !joystick_or_look_busy
            && !pointer_on_joystick
            && !press_started_on_joystick
            && !pointer_on_mobile_win
        {
            pointer.and_then(|p| self.hover_pick(rect, p, alt))
        } else {
            None
        };
        drop(vp_pick);

        if !sep_dragged || self.game.is_playing() {
            self.game.sync_view_draws(&ctx);
        }
        let vp_prepare = rostudio_core::bench::scope("vp_prepare");
        // Hover: the hovered part (or model's parts) drawn again, highlighted.
        let mut overlay = Vec::new();
        if let Some(h) = self.hover {
            self.sync_hover_refs(h);
            if let Some(rend) = self.game.renderer.as_ref() {
                for &r in &self.hover_outline_refs.1 {
                    if let Some(d) = rend.item_draws(r).and_then(|d| d.first()) {
                        overlay.push(*d);
                    }
                }
            }
        }
        let mut lines: Vec<LineVertex> = Vec::new();
        // (ROSTUDIO_NO_GRID hides it for lighting comparisons with Studio;
        // Studio's Play view has none, tools/fidelity demo shots.)
        static NO_GRID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if self.show_grid
            && !self.game.is_playing()
            && self.game.doc.kind == rostudio_core::doc::DocKind::Place
            && !*NO_GRID.get_or_init(|| std::env::var_os("ROSTUDIO_NO_GRID").is_some())
            && !self.clean_view
        {
            scene::grid_lines(&mut lines, self.ui.grid_size);
        }
        drop(vp_prepare);
        let painter = ui.painter_at(rect);
        if self.game.renderer.as_ref().is_none_or(|r| r.caps().backend == egui_wgpu::wgpu::Backend::Vulkan) {
            crate::arm_3d_renderer_probe();
        }
        let has_extra_batches = !self.plugin_ui.core_world_batches().is_empty() || self.has_core_world_gui_roots();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("rostudio_has_extra_world_batches"), has_extra_batches));
        if let Some(rend) = self.game.renderer.as_mut() {
            rend.set_wireframe_mode(self.ui.wireframe_mode);
        }
        self.game.draw_world(&ctx, &painter, rect, lines, &overlay, self.harness.run.started);
        if self.game.viewport_drawn {
            crate::note_3d_renderer_frame_ok();
        }
        if !self.game.is_playing()
            && self.game.renderer.as_ref().is_some_and(|r| r.has_stale_shadows())
        {
            ctx.request_repaint();
        }
        self.hud.viewport_drawn |= self.game.viewport_drawn;

        if !self.clean_view && rostudio_core::rostudio_settings::perf_overlay_enabled() {
            self.perf_overlay.draw(&ctx, rect);
        }

        let playing = self.game.is_playing();
        let show_gui = self.ui.show_gui;
        // The game's fingers (touch identity, touch_input.rs): the GUI has
        // them first; what it leaves goes to the game's input (play_game.rs
        // `game_viewport`, play.rs).
        // Reserve space on the top-right of CoreGui.TopBarApp for Studio's
        // floating playtest control buttons (Windowed + Stop in fullscreen, or
        // Fill-Screen in windowed playtest) so the HUD health bar never overlaps them.
        self.game.gui.play_top_right_inset = if self.game.is_playing() && !self.clean_view && self.ui.play_full {
            let [_, _, raw_r, _] = rostudio_engine::runtime::domains::gui_input::device_safe_insets();
            let win = ui.ctx().viewport_rect();
            let sr = (rect.max.x - (win.max.x - raw_r)).max(0.0);
            let side = 16.0_f32.max(sr);
            if !self.play_full_exit {
                // Two 44px buttons + 12px gap + side inset.
                side + 100.0
            } else {
                // Single 44px Fill-Screen button + side inset.
                side + 44.0
            }
        } else {
            0.0
        };
        let fingers = self.game.touch.take_game_events();
        let gui_took = self.game.draw_view_gui(&ctx, &painter, rect, &resp, show_gui, &fingers);
        // What plugins put in CoreGui, over the edit view, and the edit-mode
        // input plugins hear (src/plugin_host/widgets_ui.rs); a press a
        // CoreGui button, a handle or an active plugin's mouse took is not
        // the selection tool's.
        let plugin_took = if !playing {
            let allow_input = !modal_open && !press_started_on_overlay && !camera_moving;
            let took = self.plugin_viewport(&ctx, &painter, rect, &resp, show_gui, allow_input);
            if allow_input {
                self.plugin_keys(&ctx);
            }
            took
        } else {
            false
        };
        {
            let mut extra = self.toolbox_vf.clone();
            self.plugin_ui.collect_vf_requests(&self.game.doc, &mut extra);
            for &(_, vf) in &vf_snaps {
                let laid = self.game.gui.vf_size_of(vf).or_else(|| self.plugin_ui.vf_size_of(vf));
                let size = rostudio_engine::gui::vf_snapshot_size(&self.game.doc, vf, laid);
                if let Some(req) = rostudio_engine::gui::vf_request_for(&self.game.doc, vf, size) {
                    extra.insert(vf, req);
                }
            }
            if !sep_dragged || self.game.is_playing() || !vf_snaps.is_empty() {
                self.game.render_viewport_frames(&extra);
            }
            if let (Some(r), Some(rs)) = (self.game.renderer.as_ref(), self.game.render_state.as_ref()) {
                self.toolbox.preview.set_texture(|vf| r.vf_texture(vf));
                self.plugin_ui.set_vf_textures(|vf| r.vf_texture(vf));
                for &(snap_id, vf) in &vf_snaps {
                    if !extra.contains_key(&vf) {
                        rostudio_engine::gui::vf_snap_complete(snap_id, String::new());
                    } else if let Some(png) = r.readback_vf_png(rs, vf) {
                        let uri = format!("rbxtemp://rostudio/vf_snap_{snap_id}.png");
                        rostudio_core::assets::register_generated(&uri, png);
                        rostudio_engine::gui::vf_snap_complete(snap_id, uri);
                    }
                }
            } else {
                for &(snap_id, _) in &vf_snaps {
                    rostudio_engine::gui::vf_snap_complete(snap_id, String::new());
                }
            }
        }
        self.game.finish_view_gui_with_extra(&ctx, rect, dt, self.plugin_ui.core_world_batches());

        // Team Create collaborator camera name labels (Studio 0.748        // CloudEditAdornable): projected sphere center,
        // zero offset, centered X/Y, 14px, white text with black outline, no
        // background box, hidden when behind camera.
        if !self.cloud.collaborator_labels.is_empty() {
            let pal = crate::studio_ui::theme::current();
            let outline = Color32::from_rgba_unmultiplied(pal.canvas.r(), pal.canvas.g(), pal.canvas.b(), 210);
            let label_painter = painter.with_clip_rect(rect);
            let font = egui::FontId::proportional(14.0);
            for (world, name) in &self.cloud.collaborator_labels {
                let Some(point) = self.game.cam.project(rect, *world) else { continue; };
                if !rect.contains(point) {
                    continue;
                }
                for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    label_painter.text(
                        point + egui::vec2(dx, dy),
                        egui::Align2::CENTER_CENTER,
                        name,
                        font.clone(),
                        outline,
                    );
                }
                label_painter.text(point, egui::Align2::CENTER_CENTER, name, font.clone(), pal.text);
            }
        }

        // Playing: clicks, keys and the hotbar go to the game.
        // (a press a plugin took keeps its release and drag: not the editor's click)
        let (pressed, held) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        if pressed {
            self.plugin_ui.press_taken = plugin_took || plugin_adorn_active;
        }
        let press_taken = self.plugin_ui.press_taken;
        if !held && !pressed {
            self.plugin_ui.press_taken = false;
        }
        let game_vp_took = self.game.game_viewport(ui, rect, &resp, gui_took);
        let in_game = game_vp_took || plugin_took;

        // The Terrain Editor's brush has the left button while one is picked.
        let brushing = !in_game
            && !modal_open
            && !press_started_on_overlay
            && !pointer_on_overlay
            && !alt
            && self
                .builtin_tools
                .use_native(rostudio_core::rostudio_settings::BuiltinTool::TerrainEditor)
            && self.terrain_brush_ui(&ctx, rect, &resp, pointer, &painter);

        if self.part_drag.is_some() {
            for (key, tilt) in [(egui::Key::R, false), (egui::Key::T, true)] {
                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                    self.rotate_part_drag(tilt);
                }
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::H)) {
                crate::part_drag::HOTKEY_HELP_HIDDEN.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        // -------------------------------------------------- 2D GUI editor drag
        let allow_gui_drag = gui_drag_active() || (!pointer_on_overlay && !pointer_on_mobile_win);
        let native_gui_selected = gui_drag_active() || !self.selected_gui_objects_oriented(rect).is_empty();
        let pointer_on_core_widget = pointer.is_some_and(|p| match &core_direct_drag {
            Some(rects) => rects.iter().any(|r| r.contains(p)),
            None => self.plugin_ui.core_direct_drag_rects(visible).iter().any(|r| r.contains(p)),
        });
        let blocked_by_plugin = (plugin_took || press_taken) && (!native_gui_selected || pointer_on_core_widget);
        let gui_drag_took = if !playing
            && !modal_open
            && !press_started_on_overlay
            && allow_gui_drag
            && !ui_scrolling
            && !self.clean_view
            && self.ui.show_gui
            && !game_vp_took
            && !blocked_by_plugin
            && !brushing
            && !self.editor_joystick.is_active()
            && !pointer_on_joystick
            && !press_started_on_joystick
            && !joystick_or_look_busy
        {
            self.update_gui_2d_drag(&ctx, rect, &resp, pointer)
        } else {
            if gui_drag_active() {
                self.finish_gui_2d_drag();
            }
            false
        };

        // -------------------------------------------------- select & gizmo
        let primary_drag = resp.dragged_by(PointerButton::Primary) && !plugin_owns_viewport && !plugin_adorn_yields && !press_taken && !modal_open && !press_started_on_overlay && !ui_scrolling && (!alt || self.drag.is_some() || self.part_drag.is_some()) && !in_game && !brushing && !gui_drag_took && (self.drag.is_some() || (!joystick_or_look_busy && !pointer_on_joystick && !press_started_on_joystick && !pointer_on_mobile_win && !pointer_on_overlay));
        if resp.drag_started_by(PointerButton::Primary) && !plugin_owns_viewport && !plugin_adorn_yields && !modal_open && !press_started_on_overlay && !ui_scrolling && self.tool != Tool::None && !in_game && !press_taken && !brushing && !gui_drag_took && !joystick_or_look_busy && !pointer_on_joystick && !press_started_on_joystick && !pointer_on_mobile_win && !pointer_on_overlay {
            let start = ctx.input(|i| i.pointer.press_origin()).or(pointer);
            if let Some(p) = start {
                // A handle takes the press even with Alt held (Alt = scale all axes).
                if let Some(h) = self.handle_at(rect, &handles, p) {
                    self.start_drag(rect, h, p);
                } else if alt {
                } else if self.ui.anim.anim_open
                    && self
                        .pick(rect, p, false)
                        .or_else(|| self.pick_rig_joint_pivot(rect, p))
                        .is_some_and(|r| self.is_active_rig_part(r))
                {
                    if let Some(r) = self
                        .pick(rect, p, false)
                        .or_else(|| self.pick_rig_joint_pivot(rect, p))
                    {
                        self.select(vec![r]);
                        self.on_viewport_select_rig_part(r);
                    }
                } else if matches!(self.tool, Tool::Select | Tool::Move | Tool::Scale | Tool::Rotate | Tool::Transform)
                    && self.start_part_drag(rect, p, ctrl || shift)
                {
                    // Studio: pressing on a part and dragging moves it (src/part_drag.rs).
                } else {
                    self.marquee = Some(p);
                    self.marquee_base = if ctrl || shift { self.game.doc.selection.clone() } else { Vec::new() };
                }
            }
        }
        if primary_drag {
            if let Some(p) = ctx.input(|i| i.pointer.interact_pos()) {
                if self.drag.is_some() {
                    self.update_drag(rect, p, ctrl, alt);
                    if self.is_camera_locked() {
                        ctx.request_repaint();
                    }
                } else if let Some(d) = self.part_drag.as_mut() {
                    // Shift held: no grid snapping (DraggerContext.shouldGridSnap).
                    d.shift = shift;
                    // Alt held: keep the starting orientation (no Align Dragged Objects).
                    d.alt = alt;
                    self.update_part_drag(rect, p);
                    if self.is_camera_locked() {
                        ctx.request_repaint();
                    }
                } else if let Some(start) = self.marquee {
                    // Studio highlights what the box holds while it is dragged.
                    // From 3 px of mouse travel (DragSelector.updateDrag).
                    if (p - start).length() >= mech::DRAG_SELECT_MIN_PX {
                        self.game.doc.selection = self.marquee_pick(rect, Rect::from_two_pos(start, p));
                    }
                }
            }
        }
        if resp.drag_stopped_by(PointerButton::Primary)
            || (!ctx.input(|i| i.pointer.primary_down())
                && (self.drag.is_some() || self.marquee.is_some() || self.part_drag.is_some()))
        {
            if self.drag.is_some() {
                self.finish_drag();
            }
            if self.part_drag.is_some() {
                self.finish_part_drag();
                ctx.request_repaint();
            }
            if let Some(start) = self.marquee.take() {
                if let Some(end) = ctx.input(|i| i.pointer.interact_pos()) {
                    self.marquee_select(rect, Rect::from_two_pos(start, end));
                }
            }
        }
        if resp.clicked_by(PointerButton::Primary) && !plugin_owns_viewport && !plugin_adorn_yields && !modal_open && !press_started_on_overlay && !ui_scrolling && self.tool != Tool::None && !in_game && !press_taken && !brushing && !gui_drag_took && !joystick_or_look_busy && !pointer_on_joystick && !press_started_on_joystick && !pointer_on_mobile_win && !pointer_on_overlay {
            if let Some(p) = resp.interact_pointer_pos().or(pointer) {
                if hover_handle.is_none() && self.handle_at(rect, &handles, p).is_none() {
                    // A GUI object under the cursor is picked first, as in Studio.
                    let hit = self.game
                        .gui
                        .object_at(p)
                        .or_else(|| self.pick(rect, p, ctx.input(|i| i.modifiers.alt)))
                        .or_else(|| self.pick_rig_joint_pivot(rect, p));
                    match (hit, ctrl || shift) {
                        (Some(r), true) => {
                            if let Some(pos) = self.game.doc.selection.iter().position(|s| *s == r) {
                                self.game.doc.selection.remove(pos);
                            } else {
                                self.game.doc.selection.push(r);
                                self.on_viewport_select_rig_part(r);
                            }
                        }
                        (Some(r), false) => {
                            self.select(vec![r]);
                            self.on_viewport_select_rig_part(r);
                        }
                        (None, false) => self.game.doc.selection.clear(),
                        (None, true) => {}
                    }
                    if !self.game.is_playing() {
                        self.sync_locked_camera();
                    }
                }
            }
        }

        let over_core_menu = show_gui && pointer.is_some_and(|p| self.plugin_ui.core_pointer_over_interactive_or_opaque(p));
        if !plugin_owns_viewport && !plugin_took && !plugin_adorn_yields && !over_core_menu && !modal_open && !press_started_on_overlay && !pointer_on_overlay && !ui_scrolling && self.game.look_ended_frame != self.game.frame_no {
            self.viewport_context_menu(ui, &resp);
        }

        // ------------------------------------------------------- overlays
        if self.game.doc.revision != pre_interaction_rev && !gui_drag_took {
            self.game.scene.sync(&mut self.game.doc);
            self.game.scene_synced_frame = self.game.frame_no;
            self.game.scene_synced_rev = (self.game.doc.id, self.game.doc.revision);
        }
        let _overlays = rostudio_core::bench::scope("viewport_overlays");
        // Comparison captures show the scene alone (clean_view).
        if !self.clean_view {
            let _s = rostudio_core::bench::scope("vp_selection_outline");
            self.draw_selection(&painter, rect);
            if !self.game.is_playing() {
                self.draw_light_gizmos(&painter, rect);
            }
        }
        // Studio's hover outline (DraggerService.HoverThickness); none while
        // dragging (only the Ready state renders hover).
        // Studio Settings > Selection: Show Hover Over, Hover Over Color,
        // Hover Line Thickness.
        let show_hover = crate::studio_settings::flag("Studio", "Show Hover Over", true);
        if self.hover.is_some_and(|h| !self.game.doc.exists(h)) {
            self.hover = None;
        }
        if let Some(h) = self.hover.filter(|h| show_hover && !self.clean_view && self.part_drag.is_none() && self.drag.is_none() && self.game.doc.exists(*h)) {
            let _s = rostudio_core::bench::scope("vp_hover_outline");
            self.sync_hover_refs(h);
            let refs = std::mem::take(&mut self.hover_outline_refs.1);
            self.draw_outline_union(&painter, rect, &refs,
                Stroke::new(crate::studio_settings::hover_outline_px(), crate::studio_settings::color("Studio", "Hover Over Color", DEFAULT_3D_HOVER_COLOR)), false);
            self.hover_outline_refs.1 = refs;
        }
        // A free drag hides the handles (Studio draws only the pivot then).
        let handles = if self.part_drag.is_some() || gui_drag_took {
            Vec::new()
        } else if handles_computed
            && self.game.doc.revision == pre_interaction_rev
            && (self.game.cam.pos, self.game.cam.yaw, self.game.cam.pitch) == pre_interaction_cam
        {
            handles
        } else {
            self.handles(rect)
        };
        // A grab point per handle: arrow/handle tips, and 45° along each ring
        // (where no other ring crosses it).
        self.gizmo_points = handles
            .iter()
            .map(|(h, pts)| {
                (
                    *h,
                    if h.tool == Tool::Rotate {
                        pts[pts.len() / 8]
                    } else {
                        pts[pts.len() - 1]
                    },
                )
            })
            .collect();
        // Dragging a Move arrow: Studio draws only that arrow, a white guide
        // along its axis through the pivot, and the distance by the arrow.
        let moving = self.drag.as_ref().filter(|d| d.handle.tool == Tool::Move).map(|d| (d.handle, d.origin, d.axes.col(d.handle.axis), d.amount));
        if let Some((_, o, axis, _)) = moving {
            if let (Some(a), Some(b)) = (self.game.cam.project(rect, o - axis * 1000.0), self.game.cam.project(rect, o + axis * 1000.0)) {
                painter.with_clip_rect(rect).line_segment([a, b], Stroke::new(1.0, Color32::WHITE));
            }
        }
        if !self.clean_view
            && self.part_drag.is_none()
            && moving.is_none()
            && matches!(self.tool, Tool::Rotate | Tool::Transform)
        {
            self.draw_rotate_gizmo(&painter, rect, hover_handle);
        }
        for (h, pts) in handles.iter().filter(|_| !self.clean_view) {
            if h.tool == Tool::Rotate {
                continue;
            }
            if moving.is_some_and(|(mh, ..)| mh != *h) {
                continue;
            }
            let active =
                hover_handle == Some(*h) && self.drag.is_none();
            let c = if active {
                HOVER_COLOR
            } else {
                AXIS_COLORS[h.axis.min(2)]
            };
            match h.tool {
                Tool::Move => {
                    painter.line_segment([pts[0], pts[1]], Stroke::new(3.0, c));
                    let d = (pts[1] - pts[0]).normalized();
                    let n = Vec2::new(-d.y, d.x);
                    painter.add(egui::Shape::convex_polygon(
                        vec![pts[1] + d * 12.0, pts[1] + n * 6.0, pts[1] - n * 6.0],
                        c,
                        Stroke::NONE,
                    ));
                }
                Tool::Scale => {
                    painter.line_segment([pts[0], pts[1]], Stroke::new(2.0, c));
                    painter.circle_filled(pts[1], 7.0, c);
                }
                Tool::Rotate | Tool::Select | Tool::None | Tool::Transform => {}
            }
        }
        let pal = crate::studio_ui::theme::current();
        if let Some((mh, ..)) = moving {
            if let Some((_, pts)) = handles.iter().find(|(h, _)| *h == mh) {
                let amount = self.drag.as_ref().map(|d| d.amount).unwrap_or(0.0);
                let text = format!("{}", (amount * 1000.0).round() / 1000.0);
                let tip = pts[pts.len() - 1] + Vec2::new(-35.0, 30.0);
                let galley = painter.layout_no_wrap(text, egui::FontId::proportional(15.0), pal.text);
                let r = Rect::from_center_size(tip, galley.size() + Vec2::new(10.0, 8.0));
                painter.rect_filled(
                    r,
                    3.0,
                    Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 232),
                );
                painter.rect_stroke(r, 3.0, Stroke::new(1.0, pal.border_strong), egui::StrokeKind::Inside);
                painter.galley(r.min + Vec2::new(5.0, 4.0), galley, pal.text);
            }
        }
        // The pivot: a contrasting dot ringed in Select Color at the handles'
        // centre (Move / Scale / Rotate / Transform, also mid free drag).
        if !matches!(self.tool, Tool::Select | Tool::None) {
            if let Some(c) = self.gizmo_frame().and_then(|(o, _, _)| self.game.cam.project(rect, o)) {
                painter.circle_filled(
                    c,
                    4.5,
                    crate::studio_settings::color("Studio", "Select Color", DEFAULT_3D_SELECT_COLOR),
                );
                painter.circle_filled(c, 2.5, pal.text_on_accent);
            }
        }
        if self.ui.anim.accessory_open && !self.clean_view {
            if let Some((att_pos, att_label)) = self.active_accessory_attachment_world_pos() {
                if let Some(pt) = self.game.cam.project(rect, att_pos) {
                    let gold = Color32::from_rgb(255, 210, 64);
                    let r = 6.0;
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            pt + Vec2::new(0.0, -r),
                            pt + Vec2::new(r, 0.0),
                            pt + Vec2::new(0.0, r),
                            pt + Vec2::new(-r, 0.0),
                        ],
                        Color32::from_rgba_unmultiplied(255, 210, 64, 180),
                        Stroke::new(1.5, gold),
                    ));
                    painter.text(
                        pt + Vec2::new(9.0, -8.0),
                        egui::Align2::LEFT_CENTER,
                        att_label,
                        egui::FontId::proportional(11.0),
                        gold,
                    );
                }
            }
        }
        let marquee_end = ui
            .ctx()
            .input(|i| i.pointer.interact_pos())
            .or(pointer)
            .map(|p| rect.clamp(p));
        if let (Some(start), Some(end), false) = (self.marquee, marquee_end, self.clean_view) {
            if (end - start).length() > mech::DRAG_SELECT_MIN_PX {
                let r = Rect::from_two_pos(start, end);
                painter.rect_filled(
                    r,
                    0.0,
                    Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 36),
                );
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0, pal.accent),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // Studio's Play view shows the game alone: no tool readout, axis
        // compass or border (tools/fidelity side-by-side shots).
        if !self.game.is_playing() && !self.clean_view {
            let _s = rostudio_core::bench::scope("vp_view_selector");
            self.draw_viewport_hud(ui, rect);
            self.draw_gui_selection_overlay(&painter, rect);
            if !anim_split_active {
                self.draw_gui_quick_actions_bar(ui, rect);
            }
            self.draw_drag_hotkeys(&painter, rect);
            if self.ui.ribbon_collapsed && !anim_split_active {
                let toolbar_rects = self.collapsed_viewport_toolbar(&ctx, rect, joystick_zone, native_view_selector);
                self.game.touch.zones.ui.extend_from_slice(&toolbar_rects);
                self.ui.collapsed_toolbar_rects = toolbar_rects;
            } else {
                self.ui.collapsed_toolbar_rects.clear();
            }
        } else {
            self.ui.collapsed_toolbar_rects.clear();
        }
        // Draw floating left-side virtual joystick AFTER StarterGui, 2D GUI selection
        // overlay, and drag hotkeys so StarterGui elements never paint over it.
        if !self.clean_view {
            self.editor_joystick.draw(&painter, rect, driving, &joystick_cfg);
            if show_joystick && !driving {
                let customizer_rects =
                    self.editor_joystick.draw_customizer(&ctx, rect, &mut self.joystick_config);
                self.game.touch.zones.ui.extend_from_slice(&customizer_rects);
            }
        }
        // A Toolbox card dragged here: preview and drop (src/toolbox/glue.rs).
        if !self.game.is_playing()
            && self
                .builtin_tools
                .use_native(rostudio_core::rostudio_settings::BuiltinTool::Toolbox)
        {
            self.toolbox_viewport_drop(ui, rect, &resp);
        }
        // Multi-Client Split View selector bar over the viewport during Local Server / Play.
        if self.game.is_playing() && !self.clean_view {
            self.draw_multi_client_split_bar(&ctx, rect);
        } else {
            self.ui.multi_client_bar_rect = None;
        }
        // A game put back here from a filled screen (app.rs play_full_button):
        // the button that fills the screen with it again.
        if self.game.is_playing() && self.ui.play_full && self.play_full_exit && !self.clean_view && self.play_full_button(ui, false) {
            self.play_full_exit = false;
            ctx.request_repaint();
        }
    }

    /// Floating Local Server / Multi-Client focus switcher bar during Play sessions.
    fn draw_multi_client_split_bar(&mut self, ctx: &egui::Context, rect: Rect) {
        use rostudio_player::PlayViewTarget;
        let in_play = self
            .game
            .play
            .as_ref()
            .is_some_and(|p| p.mode == rostudio_engine::runtime::RunMode::Play);
        if !in_play || !self.ui.multi_client_split_view || rect.width() < 220.0 {
            self.ui.multi_client_bar_rect = None;
            return;
        }

        let pal = crate::studio_ui::theme::current();
        let active = self
            .game
            .pending_play_view_target()
            .or_else(|| self.game.play_view_target())
            .unwrap_or(PlayViewTarget::Client(0));
        let num_clients = self.game.play_client_count().max(1);
        let can_spawn = self.game.can_add_play_client();
        let use_grid = self.ui.multi_client_grid_layout;
        let compact = rect.width() < 520.0 || cfg!(target_os = "android");
        let tile_sz = if compact { Vec2::new(88.0, 36.0) } else { Vec2::new(112.0, 40.0) };

        let mut views = Vec::with_capacity(1 + num_clients);
        views.push(PlayViewTarget::Server);
        views.extend((0..num_clients).map(PlayViewTarget::Client));

        let cols = if use_grid { 2 } else { views.len() };
        let approx_w = (cols as f32) * (tile_sz.x + 6.0) + 16.0;
        let bar_w = self
            .ui
            .multi_client_bar_rect
            .map(|r| r.width())
            .unwrap_or(approx_w)
            .min((rect.width() - 16.0).max(180.0));
        let pos_x = (rect.center().x - bar_w * 0.5)
            .clamp(rect.min.x + 8.0, (rect.max.x - bar_w - 8.0).max(rect.min.x + 8.0));
        let pos_y = rect.min.y
            + if self.ui.play_full && !self.play_full_exit {
                mech::GUI_TOP_INSET + 6.0
            } else {
                8.0
            };

        let mut chosen: Option<PlayViewTarget> = None;
        let mut spawn_new = false;
        let mut flip_layout = false;
        let mut dismiss = false;

        let paint_tile = |ui: &mut egui::Ui, target: PlayViewTarget, is_cur: bool| -> egui::Response {
            let (tile_r, resp) = ui.allocate_exact_size(tile_sz, Sense::click());
            let fill = if is_cur {
                pal.accent_soft
            } else if resp.hovered() {
                pal.card_hover
            } else {
                pal.card
            };
            let stroke = Stroke::new(if is_cur { 1.5 } else { 1.0 }, if is_cur { pal.accent } else { pal.border });
            let p = ui.painter();
            p.rect_filled(tile_r, 6.0, fill);
            p.rect_stroke(tile_r, 6.0, stroke, egui::StrokeKind::Inside);

            let indicator_col = match target {
                PlayViewTarget::Server => if is_cur { pal.accent } else { pal.text_dim },
                PlayViewTarget::Client(_) => if is_cur { pal.accent } else { pal.success },
            };
            p.circle_filled(Pos2::new(tile_r.min.x + 10.0, tile_r.min.y + 12.0), 3.5, indicator_col);

            let (heading, caption, tooltip) = match target {
                PlayViewTarget::Server => (
                    "Server".to_string(),
                    if is_cur { "Inspecting" } else { "Server view" },
                    "Switch viewport & Explorer to Local Server".to_string(),
                ),
                PlayViewTarget::Client(idx) => (
                    format!("Client {}", idx + 1),
                    if is_cur { "Controlling" } else { "Tap to focus" },
                    format!("Focus Client {} character & camera", idx + 1),
                ),
            };
            let title_col = if is_cur { pal.text } else { pal.text_muted };
            let title_g = p.layout_no_wrap(heading, egui::FontId::proportional(if compact { 11.0 } else { 11.5 }), title_col);
            p.galley(Pos2::new(tile_r.min.x + 19.0, tile_r.min.y + 5.0), title_g, title_col);

            let cap_col = if is_cur { pal.accent } else { pal.text_dim };
            let cap_g = p.layout_no_wrap(caption.to_owned(), egui::FontId::proportional(9.5), cap_col);
            p.galley(Pos2::new(tile_r.min.x + 19.0, tile_r.min.y + 20.0), cap_g, cap_col);

            resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tooltip)
        };

        let area = egui::Area::new(egui::Id::new("multi_client_split_bar"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(pos_x, pos_y))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 238))
                    .stroke(Stroke::new(1.0, pal.border_strong))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let label = if num_clients == 1 {
                                    "Local Server · 1 Client".to_string()
                                } else {
                                    format!("Local Server · {num_clients} Clients")
                                };
                                ui.label(egui::RichText::new(label).size(11.0).strong().color(pal.text));
                                ui.add_space(6.0);
                                if ui
                                    .small_button(if use_grid { "Row" } else { "Grid" })
                                    .on_hover_text("Toggle row vs 2-column grid layout")
                                    .clicked()
                                {
                                    flip_layout = true;
                                }
                                let add_tip = if can_spawn {
                                    "Spawn an additional simulated local client (up to 4)"
                                } else {
                                    "Maximum of 4 simulated local clients reached"
                                };
                                if ui
                                    .add_enabled(can_spawn, egui::Button::new("+ Client").small())
                                    .on_hover_text(add_tip)
                                    .clicked()
                                    && can_spawn
                                {
                                    spawn_new = true;
                                }
                                if ui.small_button("×").on_hover_text("Hide Multi-Client Split View bar").clicked() {
                                    dismiss = true;
                                }
                            });
                            ui.add_space(4.0);
                            let chunk_len = if use_grid { 2 } else { views.len().max(1) };
                            for (row_i, row) in views.chunks(chunk_len).enumerate() {
                                if row_i > 0 {
                                    ui.add_space(4.0);
                                }
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    for &target in row {
                                        if paint_tile(ui, target, active == target).clicked() {
                                            chosen = Some(target);
                                        }
                                    }
                                });
                            }
                        });
                    });
            });

        let bar_rect = area.response.rect;
        self.ui.multi_client_bar_rect = Some(bar_rect);
        self.game.touch.zones.ui.push(bar_rect);

        if flip_layout {
            self.ui.multi_client_grid_layout = !self.ui.multi_client_grid_layout;
        }
        if dismiss {
            self.ui.multi_client_split_view = false;
            self.ui.multi_client_bar_rect = None;
        }
        if spawn_new {
            let _ = self.add_play_client();
        }
        if let Some(target) = chosen.filter(|&t| t != active) {
            self.show_play_target(target);
        }
    }

    pub(crate) fn draw_box(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        xf: &Xform,
        size: Vec3,
        stroke: Stroke,
    ) {
        let corners = box_corners(xf, size);
        let pts: Vec<Option<Pos2>> = corners.iter().map(|c| self.game.cam.project(rect, *c)).collect();
        for (a, b) in BOX_EDGES {
            if let (Some(pa), Some(pb)) = (pts[a], pts[b]) {
                painter.line_segment([pa, pb], stroke);
            }
        }
    }

    pub(crate) fn draw_outline(&self, painter: &egui::Painter, rect: Rect, sp: &ScenePart, stroke: Stroke) {
        self.draw_outline_union(painter, rect, &[sp.r], stroke, false);
    }

    fn draw_outline_union(&self, painter: &egui::Painter, rect: Rect, refs: &[Ref], stroke: Stroke, selection: bool) {
        // Nothing to outline: no mask (building and scanning one costs about
        // 50 M instructions at a 952x569 view, and an empty one has no edges).
        if refs.is_empty() {
            return;
        }
        let vp = self.game.cam.view_proj(rect);
        let reuse = !self.game.is_playing();
        // Nothing the per-part key reads has changed since a cached outline
        // of these parts (QuickKey): replay it without walking the parts.
        if reuse {
            let quick = self.outline_quick_key(rect, vp);
            let mut cache = self.outline_cache.borrow_mut();
            if let Some(i) = cache.entries.iter().position(|e| e.2 == Some(quick) && e.0.refs == refs) {
                let _s = rostudio_core::bench::scope("ol_quick_replay");
                let e = cache.entries.remove(i);
                painter.extend(e.1.iter().map(|edge| egui::Shape::line_segment(*edge, stroke)));
                cache.entries.push(e);
                return;
            }
        }
        // A camera turn changes projection, while the selection's meshes and
        // transforms usually stay fixed. Keep the gathered jobs for big selections.
        let prepare = reuse && selection && refs.len() >= 128;
        if prepare {
            let quick = self.outline_quick_key(rect, vp);
            let mut cache = self.outline_cache.borrow_mut();
            let cache = &mut *cache;
            if let Some(prepared) = &mut cache.prepared {
                if prepared.refs == refs
                    && prepared.inputs.same_geometry(quick)
                    && (prepared.inputs.journal == quick.journal || self.only_camera_motion_since(prepared.inputs.journal))
                {
                    if prepared.inputs.vp != quick.vp || prepared.inputs.rect != quick.rect {
                        prepared.edges = visible_outline_edges(
                            rect, vp, self.game.cam.pos, prepared, &mut cache.scratch, &mut cache.extra,
                        );
                    }
                    prepared.inputs = quick;
                    painter.extend(prepared.edges.iter().map(|edge| egui::Shape::line_segment(*edge, stroke)));
                    return;
                }
            }
        }
        let _key_scope = rostudio_core::bench::scope("ol_key");
        // What the outline is made from (OutlineKey): the view, the parts and
        // their drawn transforms, sizes, shapes and loaded meshes, and the
        // document's change journal (Bone, Motor6D and property edits). A
        // still selection reuses last frame's edges. While playing, skinned
        // poses move without journal marks: no reuse then.
        let mut parts = Vec::with_capacity(refs.len());
        let mut sources = Vec::with_capacity(refs.len());
        // (each mesh looked up once per outline, by its id's address: many
        // parts share a mesh, and one not parsed yet is read from disk again
        // on every lookup; equal ids at two addresses are just looked up twice)
        #[allow(clippy::type_complexity)]
        let mut meshes: rustc_hash::FxHashMap<(usize, usize), (Option<std::sync::Arc<Vec<[Vec3; 3]>>>, Option<std::sync::Arc<rostudio_render::skin::Base>>)> =
            rustc_hash::FxHashMap::default();
        let any_visible = refs
            .iter()
            .any(|r| self.game.scene.get(*r).is_some_and(|sp| sp.draw.alpha > 0.001));
        for r in refs {
            let Some(sp) = self.game.scene.get(*r) else {
                parts.push(None);
                continue;
            };
            if any_visible && sp.draw.alpha <= 0.001 {
                parts.push(None);
                continue;
            }
            let d = self.game.renderer.as_ref().and_then(|renderer| renderer.item_draws(*r))
                .and_then(|draws| draws.first()).unwrap_or(&sp.draw);
            let (asset, skin) = match &sp.mesh_asset {
                Some(a) => meshes
                    .entry((a.id.as_ptr() as usize, a.id.len()))
                    .or_insert_with(|| (rostudio_core::assets::mesh_triangles(&a.id), rostudio_render::skin::cached_base(&a.id)))
                    .clone(),
                None => (None, None),
            };
            let bits = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
            parts.push(Some(PartSig {
                pos: bits(d.xf.pos),
                rot: [bits(d.xf.rot.x_axis), bits(d.xf.rot.y_axis), bits(d.xf.rot.z_axis)],
                size: bits(d.size),
                mesh: d.mesh,
                asset: asset.as_ref().map_or(0, |a| std::sync::Arc::as_ptr(a) as usize),
                skin: skin.as_ref().map_or(0, |b| std::sync::Arc::as_ptr(b) as usize),
            }));
            sources.push((*r, sp, d, asset, skin.is_some()));
        }
        let key = OutlineKey {
            rect: [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            vp: vp.to_cols_array(),
            refs: refs.to_vec(),
            parts,
            journal: self.game.doc.journal_end(),
        };
        drop(_key_scope);
        // (after the key: reading it can parse a mesh, which bumps the
        // generation, and the key saw that mesh)
        let quick = reuse.then(|| self.outline_quick_key(rect, vp));
        let mut cache = self.outline_cache.borrow_mut();
        let cache = &mut *cache;
        if reuse {
            let _hit_scope = rostudio_core::bench::scope("ol_hit_lookup");
            if let Some(i) = cache.entries.iter().position(|e| e.0 == key) {
                drop(_hit_scope);
                let _s = rostudio_core::bench::scope("ol_hit_replay");
                let mut e = cache.entries.remove(i);
                painter.extend(e.1.iter().map(|edge| egui::Shape::line_segment(*edge, stroke)));
                e.2 = quick;
                cache.entries.push(e);
                return;
            }
        }
        let _mask_scope = rostudio_core::bench::scope("ol_mask");
        // What gets rasterized: each part's triangles, skipping parts wholly
        // outside the view (every triangle would be rejected on its own).
        let mut jobs: Vec<OutlineJob> = Vec::with_capacity(sources.len());
        for (r, sp, d, asset, skinned) in &sources {
            // A skinned mesh: its deformed triangles (Studio's selection
            // box and Highlight trace the drawn shape). Only a mesh with a
            // parsed skinning base can have them (posed_triangles).
            let posed_cached = sp.mesh_asset.as_ref().filter(|_| *skinned).and_then(|asset_ref| {
                #[derive(Clone, Copy, PartialEq, Eq)]
                struct SkinnedOutlineKey {
                    doc: u64,
                    tree: u64,
                    journal: u64,
                    r: Ref,
                    asset_ptr: usize,
                    asset_len: usize,
                }
                thread_local! {
                    static SKINNED_OUTLINE_CACHE: std::cell::RefCell<
                        Vec<(SkinnedOutlineKey, Option<(Vec3, Vec3)>, std::sync::Arc<IndexedTris>)>
                    > = const { std::cell::RefCell::new(Vec::new()) };
                }
                let cacheable = !self.game.is_playing();
                let key = SkinnedOutlineKey {
                    doc: self.game.doc.id,
                    tree: self.game.doc.tree_revision,
                    journal: self.game.doc.journal_end(),
                    r: *r,
                    asset_ptr: asset_ref.id.as_ptr() as usize,
                    asset_len: asset_ref.id.len(),
                };
                if cacheable {
                    if let Some(found) = SKINNED_OUTLINE_CACHE.with(|store| {
                        store
                            .borrow()
                            .iter()
                            .find(|(k, _, _)| *k == key)
                            .map(|(_, bounds, tris)| (*bounds, tris.clone()))
                    }) {
                        return Some(found);
                    }
                }
                let posed = rostudio_render::skin::posed_triangles(&self.game.doc, *r, &asset_ref.id)?;
                let result = (triangle_bounds(&posed), std::sync::Arc::new(IndexedTris::unshared(&posed)));
                if cacheable {
                    SKINNED_OUTLINE_CACHE.with(|store| {
                        let mut entries = store.borrow_mut();
                        if entries.len() >= 32 {
                            entries.remove(0);
                        }
                        entries.push((key, result.0, result.1.clone()));
                    });
                }
                Some(result)
            });
            let (bounds, tris) = match posed_cached {
                Some((b, t)) => (b, t),
                None => {
                    let t = asset.as_deref().map(Vec::as_slice).unwrap_or_else(|| rostudio_render::render::outline_triangles(d.mesh));
                    let e = cache.bounds
                        .entry((t.as_ptr() as usize, t.len()))
                        .or_insert_with(|| (triangle_bounds(t), std::sync::Arc::new(IndexedTris::new(t)), asset.clone()));
                    (e.0, e.1.clone())
                }
            };
            if !prepare && bounds.is_some_and(|(lo, hi)| part_outside_frustum(vp, d.xf, d.size, lo, hi)) {
                continue;
            }
            jobs.push((tris, d.xf, d.size));
        }
        drop(_mask_scope);
        if prepare {
            // Posed skinned vertices can read more than the renderer's draw
            // transforms. Only reuse static triangle lists between turns.
            if !sources.iter().any(|(_, _, _, _, skinned)| *skinned) {
                let mut prepared = PreparedOutline {
                    inputs: self.outline_quick_key(rect, vp),
                    refs: refs.to_vec(),
                    jobs,
                    sorted_from: None,
                    edges: Vec::new(),
                };
                prepared.edges = visible_outline_edges(
                    rect, vp, self.game.cam.pos, &mut prepared, &mut cache.scratch, &mut cache.extra,
                );
                painter.extend(prepared.edges.iter().map(|edge| egui::Shape::line_segment(*edge, stroke)));
                cache.prepared = Some(prepared);
                return;
            }
            jobs.retain(|(tris, xf, size)| {
                !tris.bounds.is_some_and(|(lo, hi)| part_outside_frustum(vp, *xf, *size, lo, hi))
            });
        }
        sort_outline_jobs(self.game.cam.pos, &mut jobs);
        let threads = outline_thread_count(jobs.iter().map(|j| j.0.corners.len()).sum());
        let edges = union_edges(rect, vp, &jobs, &mut cache.scratch, &mut cache.extra, threads);

        painter.extend(edges.iter().map(|edge| egui::Shape::line_segment(*edge, stroke)));
        if reuse {
            // The selection's and a few hovered parts' (moving the mouse
            // across parts and back doesn't redo each one).
            if cache.entries.len() >= OUTLINE_CACHE_ENTRIES {
                cache.entries.remove(0);
            }
            cache.entries.push((key, edges, quick));
        }
    }

    /// Cached list of `(motor, part0, part1, c0)` joints for the active rig overlay,
    /// invalidated whenever the document ID, tree revision, or rig reference changes.
    fn cached_rig_overlay_joints(&self, rig_r: Ref) -> std::rc::Rc<Vec<(Ref, Ref, Ref, Xform)>> {
        thread_local! {
            static RIG_OVERLAY_CACHE: std::cell::RefCell<
                Option<((u64, u64, Ref), std::rc::Rc<Vec<(Ref, Ref, Ref, Xform)>>)>
            > = const { std::cell::RefCell::new(None) };
        }
        let cache_key = (self.game.doc.id, self.game.doc.tree_revision, rig_r);
        RIG_OVERLAY_CACHE.with(|slot| {
            let mut guard = slot.borrow_mut();
            if let Some((k, cached)) = guard.as_ref() {
                if *k == cache_key {
                    return cached.clone();
                }
            }
            let rig = rostudio_engine::rig::Rig::read(&self.game.doc, rig_r);
            let joints: Vec<(Ref, Ref, Ref, Xform)> = rig
                .joints
                .iter()
                .filter(|j| {
                    matches!(
                        self.game.doc.class_of(j.motor).as_deref(),
                        Some("Motor6D" | "AnimationConstraint")
                    )
                })
                .map(|j| (j.motor, j.part0, j.part1, j.c0))
                .collect();
            let shared = std::rc::Rc::new(joints);
            *guard = Some((cache_key, shared.clone()));
            shared
        })
    }

    /// Computes the world-space joint pivot (`Part0.CFrame * C0 * Transform.pos`)
    /// so overlay markers track animated limb translations.
    pub(crate) fn rig_overlay_joint_pivot(&self, motor: Ref, p0_xf: Xform, c0: &Xform) -> Vec3 {
        let joint_origin = rostudio_engine::ltypes::cf_mul(&p0_xf, c0);
        let offset = match self.game.doc.prop(motor, "Transform") {
            Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf).pos,
            _ => Vec3::ZERO,
        };
        if offset.length_squared() > 1e-8 {
            joint_origin.apply(offset)
        } else {
            joint_origin.pos
        }
    }

    /// Screen-space hit test against active rig joint pivot markers; returns `joint.part1` on hit.
    fn pick_rig_joint_pivot(&self, rect: Rect, p: Pos2) -> Option<Ref> {
        if !self.ui.anim.anim_open {
            return None;
        }
        let rig_r = self.ui.anim.active_rig_ref()?;
        if !self.game.doc.exists(rig_r) {
            return None;
        }
        let joints = self.cached_rig_overlay_joints(rig_r);
        let hit_radius = if cfg!(target_os = "android") { 18.0 } else { 11.0 };
        joints
            .iter()
            .filter_map(|&(motor, part0, part1, c0)| {
                let p0 = self.game.scene.get(part0)?;
                let world_piv = self.rig_overlay_joint_pivot(motor, p0.xf, &c0);
                let screen_piv = self.game.cam.project(rect, world_piv)?;
                let dist = (screen_piv - p).length();
                (dist <= hit_radius).then_some((dist, part1))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, part1)| part1)
    }

    /// Renders bone sticks and joint pivot dots for the active Animation Editor rig.
    fn draw_rig_skeleton_overlay(&self, painter: &egui::Painter, rect: Rect) {
        let Some(rig_r) = self.ui.anim.active_rig_ref() else {
            return;
        };
        if !self.game.doc.exists(rig_r) {
            return;
        }
        let joints = self.cached_rig_overlay_joints(rig_r);
        if joints.is_empty() {
            return;
        }
        let active_name = self.ui.anim.selected_joint_name();
        let idle_line = Stroke::new(1.5, Color32::from_rgba_unmultiplied(110, 210, 255, 130));
        let parent_line = Stroke::new(1.25, Color32::from_rgba_unmultiplied(110, 210, 255, 130));
        let active_line = Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 212, 82, 210));
        let idle_dot = Color32::from_rgba_unmultiplied(90, 215, 255, 210);
        let active_dot = Color32::from_rgb(255, 212, 82);
        let idle_ring = Stroke::new(1.0, Color32::from_rgba_unmultiplied(12, 20, 30, 220));
        let active_ring = Stroke::new(1.5, Color32::BLACK);

        for &(motor, part0, part1, c0) in joints.iter() {
            let (Some(p0), Some(p1)) = (self.game.scene.get(part0), self.game.scene.get(part1)) else {
                continue;
            };
            let world_piv = self.rig_overlay_joint_pivot(motor, p0.xf, &c0);
            let Some(piv_px) = self.game.cam.project(rect, world_piv) else {
                continue;
            };
            let selected = self.game.doc.selection.contains(&part1)
                || active_name.is_some_and(|n| {
                    self.game.doc.dom.get_by_ref(part1).is_some_and(|inst| inst.name == n)
                });
            if let Some(p0_px) = self.game.cam.project(rect, p0.xf.pos) {
                painter.line_segment([p0_px, piv_px], parent_line);
            }
            if let Some(p1_px) = self.game.cam.project(rect, p1.xf.pos) {
                painter.line_segment([piv_px, p1_px], if selected { active_line } else { idle_line });
            }
            if selected {
                painter.circle(piv_px, 5.0, active_dot, active_ring);
            } else {
                painter.circle(piv_px, 3.5, idle_dot, idle_ring);
            }
        }
    }

    fn draw_selection(&self, painter: &egui::Painter, rect: Rect) {
        // Studio Settings > Selection: Selection Color, Selection Line Thickness.
        let refs = self.selected_parts_shared();
        self.draw_outline_union(painter, rect, &refs,
            Stroke::new(crate::studio_settings::selection_outline_px(), crate::studio_settings::color("Studio", "Select Color", DEFAULT_3D_SELECT_COLOR)), true);
        if self.ui.anim.anim_open {
            self.draw_rig_skeleton_overlay(painter, rect);
        }
        self.draw_smart_bones_overlay(painter, rect);
    }

    /// Draws translucent 3D wireframe range spheres, spot cones, and surface frustums
    /// for selected light instances or lights parented directly under selected parts/attachments.
    fn draw_light_gizmos(&self, painter: &egui::Painter, rect: Rect) {
        let doc = &self.game.doc;
        if doc.selection.is_empty() {
            return;
        }
        let is_light = |cls: &str| matches!(cls, "PointLight" | "SpotLight" | "SurfaceLight");
        let mut light_refs: Vec<Ref> = Vec::new();
        let mut push_unique = |r: Ref| {
            if !light_refs.contains(&r) {
                light_refs.push(r);
            }
        };
        for &sel in &doc.selection {
            let Some(inst) = doc.dom.get_by_ref(sel) else {
                continue;
            };
            let cls = inst.class.as_str();
            if is_light(cls) {
                push_unique(sel);
            } else if rostudio_core::doc::is_a(cls, "BasePart") || cls == "Attachment" {
                for &child in inst.children() {
                    if doc.dom.get_by_ref(child).is_some_and(|c| is_light(c.class.as_str())) {
                        push_unique(child);
                    }
                }
            }
        }
        if light_refs.is_empty() {
            return;
        }

        let vp = self.game.cam.view_proj(rect);
        let clipped = painter.with_clip_rect(rect);
        let draw_line = |a: Vec3, b: Vec3, stroke: Stroke| {
            const NEAR_CLIP_W: f32 = 1e-3;
            let mut ca = vp * a.extend(1.0);
            let mut cb = vp * b.extend(1.0);
            if ca.w <= NEAR_CLIP_W && cb.w <= NEAR_CLIP_W {
                return;
            }
            if ca.w <= NEAR_CLIP_W {
                let t = (NEAR_CLIP_W - ca.w) / (cb.w - ca.w);
                ca += (cb - ca) * t;
            } else if cb.w <= NEAR_CLIP_W {
                let t = (NEAR_CLIP_W - cb.w) / (ca.w - cb.w);
                cb += (ca - cb) * t;
            }
            let to_screen = |c: glam::Vec4| {
                let ndc = c.truncate() / c.w;
                Pos2::new(
                    rect.min.x + (ndc.x + 1.0) * 0.5 * rect.width(),
                    rect.min.y + (1.0 - ndc.y) * 0.5 * rect.height(),
                )
            };
            clipped.line_segment([to_screen(ca), to_screen(cb)], stroke);
        };
        let draw_ring = |center: Vec3, u: Vec3, v: Vec3, radius: f32, steps: usize, stroke: Stroke| {
            if radius <= 1e-4 || steps < 3 {
                return;
            }
            let mut prev = center + u * radius;
            for i in 1..=steps {
                let (s, c) = ((i as f32 / steps as f32) * std::f32::consts::TAU).sin_cos();
                let next = center + (u * c + v * s) * radius;
                draw_line(prev, next, stroke);
                prev = next;
            }
        };
        // NormalId axes: 0=+X, 1=+Y, 2=+Z, 3=-X, 4=-Y, 5=-Z (Front).
        let normal_basis = |face_id: u32| -> (Vec3, Vec3, Vec3) {
            let n = match face_id {
                0 => Vec3::X,
                1 => Vec3::Y,
                2 => Vec3::Z,
                3 => -Vec3::X,
                4 => -Vec3::Y,
                _ => -Vec3::Z,
            };
            let (u, v) = match face_id % 3 {
                0 => (Vec3::Y, Vec3::Z),
                1 => (Vec3::X, Vec3::Z),
                _ => (Vec3::X, Vec3::Y),
            };
            (n, u, v)
        };

        for light_r in light_refs {
            let Some(inst) = doc.dom.get_by_ref(light_r) else {
                continue;
            };
            let cls = inst.class.as_str();
            let host = inst.parent();
            let Some(host_cls) = doc.class_of(host) else {
                continue;
            };
            let (origin, rot, host_size) = if rostudio_core::doc::is_a(&host_cls, "BasePart") {
                let Some(xf) = rostudio_core::doc::xform_of(doc, host) else {
                    continue;
                };
                let sz = rostudio_core::doc::vec3_of(doc.prop(host, "Size")).unwrap_or(Vec3::ONE);
                (xf.pos, xf.rot, sz)
            } else if rostudio_core::doc::is_a(&host_cls, "Attachment") {
                let Some(xf) = rostudio_core::attachment::world(doc, host, true) else {
                    continue;
                };
                (xf.pos, xf.rot, Vec3::ZERO)
            } else {
                continue;
            };

            let enabled = !matches!(doc.prop(light_r, "Enabled"), Some(Variant::Bool(false)));
            let fallback_range = if cls == "PointLight" { 8.0 } else { 16.0 };
            let range = rostudio_core::doc::f32_of(doc.prop(light_r, "Range"))
                .unwrap_or(fallback_range)
                .clamp(0.0, mech::LIGHT_MAX_RANGE);
            if range <= 1e-3 {
                continue;
            }
            let mut rgb = match doc.prop(light_r, "Color") {
                Some(Variant::Color3uint8(c)) => [c.r, c.g, c.b],
                Some(Variant::Color3(c)) => [
                    (c.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (c.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                    (c.b.clamp(0.0, 1.0) * 255.0).round() as u8,
                ],
                _ => [255, 255, 255],
            };
            if rgb.iter().all(|&c| c < 12) {
                rgb = [140, 140, 140];
            }
            let primary = Stroke::new(
                1.5,
                Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], if enabled { 185 } else { 75 }),
            );
            let secondary = Stroke::new(
                1.1,
                Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], if enabled { 115 } else { 45 }),
            );
            let dot_col = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], if enabled { 225 } else { 95 });

            match cls {
                "PointLight" => {
                    let ax = (rot * Vec3::X).normalize_or_zero();
                    let ay = (rot * Vec3::Y).normalize_or_zero();
                    let az = (rot * Vec3::Z).normalize_or_zero();
                    draw_ring(origin, ax, ay, range, 48, primary);
                    draw_ring(origin, ax, az, range, 48, primary);
                    draw_ring(origin, ay, az, range, 48, primary);
                    if let Some(p) = self.game.cam.project(rect, origin) {
                        clipped.circle_filled(p, 3.0, dot_col);
                    }
                }
                "SpotLight" => {
                    let face = rostudio_core::doc::enum_u32(doc.prop(light_r, "Face")).unwrap_or(5);
                    let half_ang = (rostudio_core::doc::f32_of(doc.prop(light_r, "Angle"))
                        .unwrap_or(90.0)
                        .clamp(0.0, mech::LIGHT_MAX_ANGLE)
                        * 0.5)
                        .to_radians();
                    let (n, u, v) = normal_basis(face);
                    let dir = (rot * n).normalize_or_zero();
                    let wu = (rot * u).normalize_or_zero();
                    let wv = (rot * v).normalize_or_zero();
                    let (sin_h, cos_h) = half_ang.sin_cos();
                    let cap_center = origin + dir * (range * cos_h);
                    let cap_r = range * sin_h;
                    draw_ring(cap_center, wu, wv, cap_r, 48, primary);
                    if cap_r > 1e-4 {
                        for i in 0..8 {
                            let (s, c) = ((i as f32 / 8.0) * std::f32::consts::TAU).sin_cos();
                            let rim = cap_center + (wu * c + wv * s) * cap_r;
                            draw_line(origin, rim, if i % 2 == 0 { primary } else { secondary });
                        }
                    }
                    draw_line(origin, origin + dir * range, secondary);
                    if let Some(p) = self.game.cam.project(rect, origin) {
                        clipped.circle_filled(p, 3.0, dot_col);
                    }
                }
                "SurfaceLight" => {
                    let face = rostudio_core::doc::enum_u32(doc.prop(light_r, "Face")).unwrap_or(5);
                    let half_ang = (rostudio_core::doc::f32_of(doc.prop(light_r, "Angle"))
                        .unwrap_or(90.0)
                        .clamp(0.0, mech::LIGHT_MAX_ANGLE)
                        * 0.5)
                        .to_radians();
                    let (n, u, v) = normal_basis(face);
                    let dir = (rot * n).normalize_or_zero();
                    let wu = (rot * u).normalize_or_zero();
                    let wv = (rot * v).normalize_or_zero();
                    let face_offset = (host_size * 0.5 * n.abs()).length();
                    let face_mid = origin + rot * (n * face_offset);
                    let hu = (host_size.dot(u) * 0.5).max(0.0);
                    let hv = (host_size.dot(v) * 0.5).max(0.0);
                    let (sin_h, cos_h) = half_ang.sin_cos();
                    let far_mid = face_mid + dir * (range * cos_h);
                    let fhu = hu + range * sin_h;
                    let fhv = hv + range * sin_h;

                    let quad_at = |c: Vec3, ex: f32, ey: f32| {
                        [
                            c + wu * ex + wv * ey,
                            c - wu * ex + wv * ey,
                            c - wu * ex - wv * ey,
                            c + wu * ex - wv * ey,
                        ]
                    };
                    let near_q = quad_at(face_mid, hu, hv);
                    let far_q = quad_at(far_mid, fhu, fhv);
                    for i in 0..4 {
                        let j = (i + 1) % 4;
                        draw_line(near_q[i], near_q[j], primary);
                        draw_line(far_q[i], far_q[j], primary);
                        draw_line(near_q[i], far_q[i], primary);
                    }
                    draw_line(face_mid, face_mid + dir * range, secondary);
                    if let Some(p) = self.game.cam.project(rect, face_mid) {
                        clipped.circle_filled(p, 3.0, dot_col);
                    }
                }
                _ => {}
            }
        }
    }

    /// Releasing the box keeps what it held (with Shift / Ctrl, added to
    /// the selection it started from).
    fn marquee_select(&mut self, rect: Rect, area: Rect) {
        if area.size().length() < mech::DRAG_SELECT_MIN_PX {
            return;
        }
        let picked = self.marquee_pick(rect, area);
        self.select(picked);
    }

    /// The box's selection, as Studio's DraggerSchemaCore.beginBoxSelect and
    /// DragSelector.updateDrag / getSelectionFrustum: every unlocked part
    /// stands for its selectable (its top Model, else itself), and a
    /// selectable is in the box when its centre — a Model's bounding box
    /// centre, a part's position — is inside the four planes through the
    /// camera and the box's corners (the same as projecting inside the box,
    /// in front of the camera). Added to the base selection (Shift / Ctrl).
    fn marquee_pick(&mut self, rect: Rect, area: Rect) -> Vec<Ref> {
        let _p = rostudio_core::bench::scope("marquee_pick");
        let key = (self.game.doc.id, self.game.doc.journal_end());
        if self.marquee_centres.key != Some(key) || self.game.is_playing() {
            self.marquee_centres = MarqueeCentres {
                key: Some(key),
                targets: self.collect_marquee_centres(),
            };
        }
        let mut picked = self.marquee_base.clone();
        let mut seen: rustc_hash::FxHashSet<_> = picked.iter().copied().collect();
        if !self.game.is_playing() && self.ui.show_gui && !self.clean_view {
            let gui_hits = self.game.gui.objects_in_rect(area);
            if !gui_hits.is_empty() {
                for r in gui_hits {
                    if seen.insert(r) {
                        picked.push(r);
                    }
                }
                return picked;
            }
        }
        let view_proj = self.game.cam.view_proj(rect);
        for &(target, centre) in &self.marquee_centres.targets {
            let clip = view_proj * centre.extend(1.0);
            if clip.w <= 1e-4 {
                continue;
            }
            let ndc = clip.truncate() / clip.w;
            let point = egui::pos2(
                rect.min.x + (ndc.x + 1.0) * 0.5 * rect.width(),
                rect.min.y + (1.0 - ndc.y) * 0.5 * rect.height(),
            );
            if area.contains(point) && seen.insert(target) {
                picked.push(target);
            }
        }
        picked
    }

    fn collect_marquee_centres(&self) -> Vec<(Ref, Vec3)> {
        let _p = rostudio_core::bench::scope("marquee_centres");
        // selectable -> (centre if a part, else the box of its parts)
        let mut order: Vec<Ref> = Vec::new();
        let mut centres: std::collections::HashMap<Ref, Result<Vec3, (Vec3, Vec3)>> = std::collections::HashMap::new();
        for sp in &self.game.scene.parts {
            if matches!(self.game.doc.prop(sp.r, "Locked"), Some(Variant::Bool(true))) {
                continue;
            }
            let t = self.selection_target(sp.r);
            if t == sp.r {
                order.push(t);
                centres.insert(t, Ok(sp.xf.pos));
                continue;
            }
            let m = sp.xf.rot;
            let half = (m.x_axis.abs() * sp.size.x + m.y_axis.abs() * sp.size.y + m.z_axis.abs() * sp.size.z) * 0.5;
            let (lo, hi) = (sp.xf.pos - half, sp.xf.pos + half);
            match centres.get_mut(&t) {
                Some(Err((a, b))) => {
                    *a = a.min(lo);
                    *b = b.max(hi);
                }
                _ => {
                    order.push(t);
                    centres.insert(t, Err((lo, hi)));
                }
            }
        }
        order.into_iter().map(|target| {
            let centre = match centres[&target] {
                Ok(centre) => centre,
                Err((lo, hi)) => (lo + hi) * 0.5,
            };
            (target, centre)
        }).collect()
    }

    fn view_selector_rect(rect: Rect) -> Rect {
        Rect::from_min_size(egui::pos2(rect.right() - 100.0, rect.top() + 8.0), Vec2::splat(92.0))
    }

    fn draw_viewport_hud(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let area = Self::view_selector_rect(rect);
        let p = ui.painter().clone();
        let pal = crate::studio_ui::theme::current();
        if let Some(drag) = &self.drag {
            let unit = if drag.handle.tool == Tool::Rotate { "°" } else { " studs" };
            let text = format!("{}: {:+.2}{unit}", drag.handle.tool.label(), drag.amount);
            let galley = p.layout_no_wrap(text, egui::FontId::proportional(13.0), pal.text);
            let pad = Vec2::new(8.0, 4.0);
            let pill_pos = if self.ui.ribbon_collapsed {
                let top_y = self
                    .ui
                    .collapsed_toolbar_rects
                    .first()
                    .map(|r| r.max.y + 8.0)
                    .unwrap_or(rect.min.y + 52.0);
                egui::pos2(rect.min.x + 58.0, top_y)
            } else {
                rect.min + Vec2::splat(10.0)
            };
            let pill = Rect::from_min_size(pill_pos, galley.size() + pad * 2.0);
            p.rect_filled(
                pill,
                4.0,
                Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 215),
            );
            p.rect_stroke(pill, 4.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
            p.galley(pill.min + pad, galley, pal.text);
        }
        if !self
            .builtin_tools
            .use_native(rostudio_core::rostudio_settings::BuiltinTool::ViewSelector)
            || !self.ui.show_view_selector
        {
            ui.ctx().data_mut(|d| {
                d.remove::<(Pos2, std::time::Instant)>(egui::Id::new("view_selector_hold_hide"));
            });
            return;
        }
        let (press_origin, primary_down, interact_pos, window_unfocused) = ui.input(|i| {
            (
                i.pointer.press_origin(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
                i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::WindowFocused(false))),
            )
        });
        let press_started_in_selector = press_origin.is_some_and(|o| area.contains(o));
        let hold_id = egui::Id::new("view_selector_hold_hide");
        let mut hold_overlay: Option<(f32, u32)> = None;
        if window_unfocused || !primary_down || !press_started_in_selector {
            ui.ctx().data_mut(|d| d.remove::<(Pos2, std::time::Instant)>(hold_id));
        } else if let Some(orig) = press_origin {
            let moved_too_far = interact_pos.is_some_and(|q| {
                q.distance(orig) > crate::editor_joystick::HOLD_HIDE_SLOP_PT
            });
            if moved_too_far {
                ui.ctx().data_mut(|d| d.remove::<(Pos2, std::time::Instant)>(hold_id));
            } else {
                let (held_orig, since) = ui.ctx().data_mut(|d| {
                    let entry = d.get_temp::<(Pos2, std::time::Instant)>(hold_id);
                    match entry {
                        Some((o, t)) if o.distance(orig) <= crate::editor_joystick::HOLD_HIDE_SLOP_PT => (o, t),
                        _ => {
                            let now = std::time::Instant::now();
                            d.insert_temp(hold_id, (orig, now));
                            (orig, now)
                        }
                    }
                });
                let _ = held_orig;
                let elapsed = since.elapsed();
                if elapsed >= crate::editor_joystick::HOLD_HIDE_DURATION {
                    ui.ctx().data_mut(|d| d.remove::<(Pos2, std::time::Instant)>(hold_id));
                    self.ui.show_view_selector = false;
                    rostudio_core::rostudio_settings::set_show_view_selector(false);
                    self.info("View Selector hidden. Re-enable it in View menu or Studio Settings.");
                    return;
                } else if elapsed >= crate::editor_joystick::HOLD_HIDE_SHOW_DELAY {
                    let total = crate::editor_joystick::HOLD_HIDE_DURATION.as_secs_f32();
                    let progress = (elapsed.as_secs_f32() / total).clamp(0.0, 1.0);
                    let rem = (total - elapsed.as_secs_f32()).max(0.0).ceil() as u32;
                    hold_overlay = Some((progress, rem.max(1)));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                } else {
                    ui.ctx().request_repaint_after(
                        crate::editor_joystick::HOLD_HIDE_SHOW_DELAY
                            .saturating_sub(elapsed)
                            .min(std::time::Duration::from_millis(50)),
                    );
                }
            }
        }
        let suppress_selector_input = (primary_down && !press_started_in_selector) || hold_overlay.is_some();
        let view = self.game.cam.view();
        let center = area.center() - Vec2::new(0.0, 5.0);
        let project = |v: Vec3| { let v = view.transform_vector3(v); center + Vec2::new(v.x, -v.y) * 29.0 };
        // The selector's meshes depend only on the view's rotation and where
        // it sits: kept until either changes (SelectorCache).
        let rot = glam::Mat3::from_mat4(view);
        let view_key: [u32; 11] = {
            let c = rot.to_cols_array();
            let mut k = [0u32; 11];
            for (i, v) in c.iter().enumerate() { k[i] = v.to_bits(); }
            k[9] = center.x.to_bits();
            k[10] = center.y.to_bits();
            k
        };
        let pointer = if suppress_selector_input { None } else { ui.input(|i| i.pointer.hover_pos()) };
        let selector_resource = |id: &str| {
            rostudio_core::assets::resolve(id, None).filter(|p| p.is_file()).or_else(|| {
                let root = rostudio_core::assets::content_dir().canonicalize().ok()?;
                let p = root.parent()?.join("StudioContent").join(id.strip_prefix("rbxasset://")?);
                p.is_file().then_some(p)
            })
        };
        // Axis.mesh is a 1.06-unit bar scaled by 0.9, centered at the
        // model-relative positions recorded in ViewSelector.rbxm.
        for (i, axis) in Vec3::AXES.iter().enumerate() {
            let mid = [Vec3::new(0.01,-0.48,-0.48), Vec3::new(-0.48,-0.03,-0.48), Vec3::new(-0.48,-0.48,0.01)][i] / 0.475;
            let half = *axis * (0.53*0.9/0.475);
            let end = project(mid+half);
            let color = [Color32::from_rgb(239,65,87),Color32::from_rgb(72,228,133),Color32::from_rgb(50,94,248)][i];
            p.line_segment([project(mid-half),end], Stroke::new(0.76, color));
            p.text(end, egui::Align2::CENTER_CENTER, ["X","Y","Z"][i], egui::FontId::proportional(9.0), color);
        }
        // Render the shipped rounded mesh once. Backface culling prevents
        // translucent rear surfaces and overlapping guessed face fills.
        static SELECTOR: std::sync::OnceLock<rostudio_core::mesh::MeshData> = std::sync::OnceLock::new();
        // An existing content download can gain the selector while this
        // editor is running. Only cache a mesh after a successful read.
        if SELECTOR.get().is_none() {
            if let Some(geometry) = selector_resource("rbxasset://models/ViewSelector/Basic.mesh")
                .and_then(|path| std::fs::read(path).ok())
                .and_then(|bytes| rostudio_core::mesh::parse(&bytes).ok())
            {
                let _ = SELECTOR.set(geometry);
            }
        }
        let Some(geometry) = SELECTOR.get() else { return };
        {
            let cache = &mut self.selector_cache;
            if cache.body.as_ref().is_none_or(|b| b.0 != view_key) {
                // Only the projection and the facing test follow the view;
                // the lit colours and model positions are fixed (SelectorPrep).
                let prep = selector_prep(geometry);
                let mut mesh = egui::Mesh::default();
                mesh.vertices.reserve(prep.body.len() * 3);
                mesh.indices.reserve(prep.body.len() * 3);
                for t in &prep.body {
                    if view.transform_vector3(t.facing).z <= 0.0 { continue; }
                    let start = mesh.vertices.len() as u32;
                    for (q, c) in t.q.iter().zip(t.color) {
                        mesh.colored_vertex(project(*q), c);
                    }
                    mesh.add_triangle(start,start+1,start+2);
                }
                cache.body = Some((view_key, std::sync::Arc::new(mesh)));
            }
            if let Some((_, mesh)) = &cache.body {
                p.add(egui::Shape::Mesh(mesh.clone()));
            }
        }
        let mut faces = Vec::new();
        for (face_index, &(label, key, normal, u, v)) in SELECTOR_FACES.iter().enumerate() {
            let depth = view.transform_vector3(normal).z;
            if depth <= 0.001 { continue; }

            let points = [normal-u-v*0.65, normal-u*0.65-v, normal+u*0.65-v, normal+u-v*0.65, normal+u+v*0.65, normal+u*0.65+v, normal-u*0.65+v, normal-u+v*0.65].map(project);
            faces.push((depth, face_index, label, key, normal, u, v, points));
        }
        faces.sort_by(|a,b| a.0.total_cmp(&b.0));
        for (_depth, face_index, label, key, normal, u, v, points) in faces {
            let bounds = Rect::from_points(&points);
            self.ui_rects.insert(key, bounds);
            let response = ui.interact(bounds, egui::Id::new(key), Sense::click());
            let inside = pointer.is_some_and(|q| {
                let mut sign = 0.0_f32;
                for i in 0..points.len() {
                    let a=points[i]; let b=points[(i+1)%points.len()];
                    let cross=(b.x-a.x)*(q.y-a.y)-(b.y-a.y)*(q.x-a.x);
                    if cross.abs()>0.01 { if sign*cross<0.0 { return false; } sign=cross; }
                }
                true
            });
            // Studio ships the face lettering as a decal, including its contour.
            // Retain that rasterization instead of re-typesetting projected text.
            let texture_key = egui::Id::new(("selector-decal", label, inside));
            let texture = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(texture_key));
            let texture = texture.or_else(|| {
                let id = format!("rbxasset://textures/ViewSelector/{}{}.png", label.to_lowercase(), if inside { "_hover" } else { "" });
                let bytes = std::fs::read(selector_resource(&id)?).ok()?;
                let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
                let image = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize,img.height() as usize], img.as_raw());
                let t = ui.ctx().load_texture(id, image, egui::TextureOptions::LINEAR);
                ui.ctx().data_mut(|d| d.insert_temp(texture_key,t.clone()));
                Some(t)
            });
            if let Some(texture) = texture {
                let face_key = (label, texture.id());
                if let Some((_, mesh)) = self.selector_cache.faces.iter().find(|f| f.0 == (face_key, view_key)) {
                    p.add(egui::Shape::Mesh(mesh.clone()));
                } else {
                let mut mesh = egui::Mesh::with_texture(texture.id());
                {
                    // This face's triangles and lettering UVs are fixed
                    // (SelectorPrep); the view decides which face the camera.
                    let _ = (u, v);
                    let prep = selector_prep(geometry);
                    for t in &prep.faces[face_index] {
                        if view.transform_vector3(t.n).z <= 0.0 { continue; }
                        let start = mesh.vertices.len() as u32;
                        for (q, uv) in t.q.iter().zip(t.uv) {
                            mesh.vertices.push(egui::epaint::Vertex { pos: project(*q),
                                uv,
                                color: Color32::from_white_alpha(204) });
                        }
                        mesh.add_triangle(start,start+1,start+2);
                    }
                }
                let mesh = std::sync::Arc::new(mesh);
                let faces = &mut self.selector_cache.faces;
                faces.retain(|f| f.0.0.0 != label || f.0.1 != view_key);
                faces.push(((face_key, view_key), mesh.clone()));
                if faces.len() > 12 {
                    faces.remove(0);
                }
                p.add(egui::Shape::Mesh(mesh));
                }
            }
            if inside {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if response.clicked() && press_started_in_selector && hold_overlay.is_none() {
                    self.game.cam.animate_view(normal);
                }
            }
        }
        // Studio exposes quarter-turn arrows around the aligned face.
        if self.game.cam.forward().abs().max_element() > 0.999 {
            for (offset, direction) in [(Vec2::new(-40.0,0.0), -self.game.cam.right()),
                (Vec2::new(40.0,0.0), self.game.cam.right()),
                (Vec2::new(0.0,-40.0), self.game.cam.up()),
                (Vec2::new(0.0,40.0), -self.game.cam.up())] {
                let c=center+offset;
                let d=offset.normalized(); let t=Vec2::new(-d.y,d.x);
                let r=Rect::from_center_size(c, Vec2::splat(15.0));
                let response=ui.interact(r, egui::Id::new(("view-turn",offset.x as i32,offset.y as i32)),Sense::click());
                p.add(egui::Shape::convex_polygon(vec![c+d*5.0,c-d*4.0+t*4.0,c-d*4.0-t*4.0],
                    if response.hovered() { pal.accent } else { pal.text_muted }, Stroke::NONE));
                if response.clicked() && press_started_in_selector && hold_overlay.is_none() {
                    self.game.cam.animate_view(direction);
                }
            }
        }
        if let Some((progress, rem_secs)) = hold_overlay {
            crate::editor_joystick::paint_hold_to_hide_overlay(&p, center, 40.0, area, progress, rem_secs);
        }

    }

}

/// The parts' new (CFrame, Size) for a handle drag of `d` studs (Move,
/// Scale) or degrees (Rotate).
fn gizmo_updates(drag: &GizmoDrag, dir: Vec3, d: f32, symmetric: bool, uniform: bool) -> Vec<(Ref, Xform, Vec3)> {
    let h = drag.handle;
    let mut updates = Vec::new();
    match h.tool {
        Tool::Move => {
            for (r, xf, size) in &drag.parts {
                updates.push((*r, Xform { pos: xf.pos + dir * d, rot: xf.rot }, *size));
            }
        }
        // ExtrudeHandlesImplementation.axesToScale: all three axes when Alt is
        // held, or when the selection is more than one loose part. Then the
        // selection's box scales as one: sizes and offsets by the same factor,
        // about the opposite face (Ctrl: about the centre).
        Tool::Scale if uniform || drag.parts.len() > 1 => {
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for (_, xf, size) in &drag.parts {
                for a in 0..3 {
                    let ax = drag.axes.col(a);
                    let c = (xf.pos - drag.origin).dot(ax);
                    let e: f32 = (0..3).map(|i| xf.rot.col(i).dot(ax).abs() * size[i] * 0.5).sum();
                    lo[a] = lo[a].min(c - e);
                    hi[a] = hi[a].max(c + e);
                }
            }
            let a = h.axis;
            let extent = (hi[a] - lo[a]).max(1e-6);
            let min_dim = drag.parts.iter().map(|(_, _, s)| s.min_element()).fold(f32::INFINITY, f32::min);
            let f = ((extent + d * if symmetric { 2.0 } else { 1.0 }) / extent)
                .max(rostudio_core::mech::MIN_PART_SIZE / min_dim.max(1e-6));
            let centre = drag.origin + drag.axes * ((lo + hi) * 0.5);
            let anchor = if symmetric { centre } else { centre - dir * (extent * 0.5) };
            for (r, xf, size) in &drag.parts {
                updates.push((*r, Xform { pos: anchor + (xf.pos - anchor) * f, rot: xf.rot }, *size * f));
            }
        }
        Tool::Scale => {
            for (r, xf, size) in &drag.parts {
                // Grow the part's own axis closest to the dragged direction, one side only.
                let k = (0..3)
                    .max_by(|a, b| xf.rot.col(*a).dot(dir).abs().total_cmp(&xf.rot.col(*b).dot(dir).abs()))
                    .unwrap_or(0);
                let along = xf.rot.col(k) * xf.rot.col(k).dot(dir).signum();
                let (s, grow) = crate::part_drag::scaled_size(*size, k, d, symmetric, uniform);
                updates.push((
                    *r,
                    Xform { pos: xf.pos + along * grow * if symmetric { 0.0 } else { 0.5 }, rot: xf.rot },
                    s,
                ));
            }
        }
        Tool::Rotate => {
            let rot = Mat3::from_axis_angle(drag.world_axis, d.to_radians());
            for (r, xf, size) in &drag.parts {
                let nx = Xform { pos: drag.origin + rot * (xf.pos - drag.origin), rot: rot * xf.rot }.orthonormalized();
                updates.push((*r, nx, *size));
            }
        }
        Tool::Select | Tool::None | Tool::Transform => {}
    }
    updates
}

/// The view selector's faces: label, hit key, outward normal and the
/// lettering's u / v axes.
const SELECTOR_FACES: [(&str, &str, Vec3, Vec3, Vec3); 6] = [
    ("Right", "view.right", Vec3::X, Vec3::NEG_Z, Vec3::Y),
    ("Left", "view.left", Vec3::NEG_X, Vec3::Z, Vec3::Y),
    ("Top", "view.top", Vec3::Y, Vec3::NEG_X, Vec3::Z),
    ("Bottom", "view.bottom", Vec3::NEG_Y, Vec3::NEG_X, Vec3::NEG_Z),
    ("Back", "view.back", Vec3::Z, Vec3::X, Vec3::Y),
    ("Front", "view.front", Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
];

/// One body triangle of the view selector: model positions (/25), the
/// vertex colours and the normal its facing test uses.
struct SelectorBodyTri {
    facing: Vec3,
    q: [Vec3; 3],
    color: [Color32; 3],
}

/// One lettering triangle of a selector face.
struct SelectorFaceTri {
    n: Vec3,
    q: [Vec3; 3],
    uv: [Pos2; 3],
}

/// What the view selector draws that doesn't depend on the view, worked
/// out once from Basic.mesh (the camera turning used to redo the lighting,
/// face membership and UVs of every triangle each frame). Same arithmetic
/// as before, so the meshes are bit-identical.
struct SelectorPrep {
    body: Vec<SelectorBodyTri>,
    faces: [Vec<SelectorFaceTri>; 6],
}

fn selector_prep(geometry: &'static rostudio_core::mesh::MeshData) -> &'static SelectorPrep {
    static PREP: std::sync::OnceLock<SelectorPrep> = std::sync::OnceLock::new();
    PREP.get_or_init(|| {
        let mut body = Vec::new();
        let mut faces: [Vec<SelectorFaceTri>; 6] = Default::default();
        for (tri, ns) in geometry.positions.chunks_exact(3).zip(geometry.normals.chunks_exact(3)) {
            let q = [tri[0] / 25.0, tri[1] / 25.0, tri[2] / 25.0];
            // Model: color (181,187,199), transparency .5; viewport
            // ambient 200/255, directional 140/255 along (-1,-1,-1).
            let color = [0, 1, 2].map(|i| {
                let light = (200.0/255.0 + 140.0/255.0*ns[i].dot(Vec3::ONE.normalize()).max(0.0)).min(1.0);
                Color32::from_rgba_unmultiplied((181.0*light) as u8,(187.0*light) as u8,(199.0*light) as u8,128)
            });
            body.push(SelectorBodyTri { facing: (ns[0]+ns[1]+ns[2])/3.0, q, color });
            let n = (ns[0]+ns[1]+ns[2]).normalize_or_zero();
            for (i, &(_, _, normal, u, v)) in SELECTOR_FACES.iter().enumerate() {
                if n.dot(normal) < n.abs().max_element()-0.0001 { continue; }
                let uv = q.map(|q| egui::pos2((q.dot(u)+1.0)*0.5,(1.0-q.dot(v))*0.5));
                faces[i].push(SelectorFaceTri { n, q, uv });
            }
        }
        SelectorPrep { body, faces }
    })
}

/// The view selector's projected meshes (draw_viewport_hud), for one view
/// rotation and position: the body, and each face's lettering by (label,
/// texture).
#[derive(Default)]
pub struct SelectorCache {
    body: Option<([u32; 11], std::sync::Arc<egui::Mesh>)>,
    #[allow(clippy::type_complexity)]
    faces: Vec<(((&'static str, egui::TextureId), [u32; 11]), std::sync::Arc<egui::Mesh>)>,
}

/// Outlines kept from earlier frames (newest last), at most this many.
const OUTLINE_CACHE_ENTRIES: usize = 6;

/// One outlined part as the outline last saw it (bit-exact floats).
#[derive(PartialEq)]
struct PartSig {
    pos: [u32; 3],
    rot: [[u32; 3]; 3],
    size: [u32; 3],
    mesh: rostudio_render::render::MeshKind,
    /// The loaded mesh / skinning base (their allocation: a new download is a new one).
    asset: usize,
    skin: usize,
}

/// What can change an outline's OutlineKey without walking its parts: the
/// view (bits), the document journal (scene membership and properties),
/// the scene, the renderer's draws (items_generation) and the meshes,
/// outline triangles and skinning bases (assets::mesh_generation). Equal
/// to an entry's (with the same parts) means its OutlineKey would match.
#[derive(Clone, Copy, PartialEq, Eq)]
struct QuickKey {
    doc: u64,
    rect: [u32; 4],
    vp: [u32; 16],
    journal: u64,
    scene: (u64, usize),
    items: u64,
    meshes: u64,
}

impl QuickKey {
    fn same_geometry(self, other: Self) -> bool {
        self.doc == other.doc && self.scene == other.scene && self.items == other.items && self.meshes == other.meshes
    }
}

impl Editor {
    fn outline_quick_key(&self, rect: Rect, vp: Mat4) -> QuickKey {
        QuickKey {
            doc: self.game.doc.id,
            rect: [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::to_bits),
            vp: vp.to_cols_array().map(f32::to_bits),
            journal: self.game.doc.journal_end(),
            scene: (self.game.scene.doc_id, self.game.scene.parts.len()),
            // (no renderer: no draws to differ)
            items: self.game.renderer.as_ref().map_or(u64::MAX, |r| r.items_generation()),
            meshes: rostudio_core::assets::mesh_generation(),
        }
    }
}

/// Everything a union outline's edges depend on.
#[derive(PartialEq)]
struct OutlineKey {
    rect: [f32; 4],
    vp: [f32; 16],
    refs: Vec<Ref>,
    parts: Vec<Option<PartSig>>,
    journal: u64,
}

/// Outline edges kept between frames, and the mask's buffers (reused, so a
/// recompute neither allocates nor clears a whole view-sized buffer).
#[derive(Default)]
pub struct OutlineCache {
    #[allow(clippy::type_complexity)]
    entries: Vec<(OutlineKey, Vec<[Pos2; 2]>, Option<QuickKey>)>,
    scratch: MaskScratch,
    prepared: Option<PreparedOutline>,
    /// Model-space bounds and shared-corner form of each triangle list the outline has drawn, by
    /// (address, length). Primitives are static; a loaded mesh's Arc is
    /// held here, so its address can't be reused by another mesh.
    #[allow(clippy::type_complexity)]
    bounds: rustc_hash::FxHashMap<(usize, usize), (Option<(Vec3, Vec3)>, std::sync::Arc<IndexedTris>, Option<std::sync::Arc<Vec<[Vec3; 3]>>>)>,
    /// The other rasterizing threads' buffers (each all zeros between uses).
    extra: Vec<MaskScratch>,
}

/// One part's triangles (model space) and how it's drawn.
type OutlineJob = (std::sync::Arc<IndexedTris>, Xform, Vec3);

struct PreparedOutline {
    inputs: QuickKey,
    refs: Vec<Ref>,
    jobs: Vec<OutlineJob>,
    sorted_from: Option<[u32; 3]>,
    edges: Vec<[Pos2; 2]>,
}

fn sort_outline_jobs(eye: Vec3, jobs: &mut [OutlineJob]) {
    // Big, near parts first: coverage of the view lets later parts skip rows.
    jobs.sort_by_cached_key(|(_, xf, size)| {
        let reach = size.x * size.y + size.y * size.z + size.x * size.z;
        std::cmp::Reverse((reach / (xf.pos - eye).length_squared().max(1e-3)).to_bits())
    });
}

fn outline_thread_count(triangles: usize) -> usize {
    if triangles < OUTLINE_PARALLEL_TRIANGLES {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, outline_threads())
    }
}

fn visible_outline_edges(
    rect: Rect, vp: Mat4, eye: Vec3, prepared: &mut PreparedOutline, main: &mut MaskScratch, extra: &mut Vec<MaskScratch>,
) -> Vec<[Pos2; 2]> {
    let scope = rostudio_core::bench::scope("ol_prepared_cull");
    let eye_key = eye.to_array().map(f32::to_bits);
    if prepared.sorted_from != Some(eye_key) {
        sort_outline_jobs(eye, &mut prepared.jobs);
        prepared.sorted_from = Some(eye_key);
    }
    let jobs: Vec<_> = prepared.jobs.iter().filter(|(tris, xf, size)| {
        !tris.bounds.is_some_and(|(lo, hi)| part_outside_frustum(vp, *xf, *size, lo, hi))
    }).collect();
    let threads = outline_thread_count(jobs.iter().map(|j| j.0.corners.len()).sum());
    drop(scope);
    union_edges(rect, vp, &jobs, main, extra, threads)
}

/// A triangle list with its corners shared: each distinct point (by its
/// exact bits) once, and the triangles as indices into them. The outline
/// projects each point once instead of once per triangle using it, with the
/// same arithmetic, so the projected corners are bit-identical.
pub struct IndexedTris {
    points: Vec<Vec3>,
    corners: Vec<[u32; 3]>,
    /// The box around the points (None: empty or not finite).
    bounds: Option<(Vec3, Vec3)>,
}

impl IndexedTris {
    fn new(triangles: &[[Vec3; 3]]) -> Self {
        let mut index: std::collections::HashMap<[u32; 3], u32> = std::collections::HashMap::new();
        let mut points = Vec::new();
        let corners = triangles
            .iter()
            .map(|t| {
                t.map(|p| {
                    *index.entry([p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]).or_insert_with(|| {
                        points.push(p);
                        points.len() as u32 - 1
                    })
                })
            })
            .collect();
        Self { bounds: triangle_bounds(triangles), points, corners }
    }

    /// Without looking for shared corners (a skinned pose, made each frame).
    fn unshared(triangles: &[[Vec3; 3]]) -> Self {
        Self {
            points: triangles.iter().flatten().copied().collect(),
            corners: (0..triangles.len() as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect(),
            bounds: triangle_bounds(triangles),
        }
    }
}

/// The union outline of `jobs` seen through `vp` (SilhouetteMask). Big
/// outlines rasterize on `threads` threads, each into its own coverage
/// deltas, summed after: the union (coverage > 0), and so the edges and
/// their order, are the same as on one thread.
fn union_edges(rect: Rect, vp: Mat4, jobs: &[impl std::borrow::Borrow<OutlineJob> + Sync], main: &mut MaskScratch, extra: &mut Vec<MaskScratch>, threads: usize) -> Vec<[Pos2; 2]> {
    let _mask_scope = rostudio_core::bench::scope("ol_raster");
    // One job: its triangles, unless every row it could touch is covered
    // already (its triangles would each skip those rows: SilhouetteMask::triangle).
    let draw = |mask: &mut SilhouetteMask<'_>, clip: &mut Vec<glam::Vec4>, (tris, xf, size): &OutlineJob| {
        if let Some((lo, hi)) = tris.bounds {
            if mask.rows_covered(vp, *xf, *size, lo, hi) {
                return;
            }
        }
        clip.clear();
        clip.extend(tris.points.iter().map(|p| vp * (xf.pos + xf.rot * (*p * *size)).extend(1.0)));
        for c in &tris.corners {
            mask.triangle([clip[c[0] as usize], clip[c[1] as usize], clip[c[2] as usize]]);
        }
    };
    // Threads take the jobs (biggest first) one at a time from a shared
    // counter, so each fills its own rows early and skips more.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let raster = |mask: &mut SilhouetteMask<'_>| {
        let mut clip: Vec<glam::Vec4> = Vec::new();
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(job) = jobs.get(i) else { break };
            draw(mask, &mut clip, job.borrow());
        }
    };
    let shared: Vec<std::sync::atomic::AtomicBool> = if threads > 1 {
        (0..SilhouetteMask::rows_for(rect)).map(|_| std::sync::atomic::AtomicBool::new(false)).collect()
    } else {
        Vec::new()
    };
    let shared = &shared[..];
    let mask = if threads <= 1 {
        let mut mask = SilhouetteMask::new(rect, main);
        raster(&mut mask);
        mask
    } else {
        let others = threads - 1;
        if extra.len() < others {
            extra.resize_with(others, Default::default);
        }
        let (mut mask, boxes) = std::thread::scope(|sc| {
            let handles: Vec<_> = extra[..others]
                .iter_mut()
                .map(|scratch| {
                    let raster = &raster;
                    sc.spawn(move || {
                        let mut m = SilhouetteMask::new(rect, scratch);
                        m.shared = Some(shared);
                        raster(&mut m);
                        (m.x0, m.x1, m.y0, m.y1)
                    })
                })
                .collect();
            let mut m = SilhouetteMask::new(rect, main);
            m.shared = Some(shared);
            raster(&mut m);
            let boxes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap_or((usize::MAX, 0, usize::MAX, 0))).collect();
            (m, boxes)
        });
        let _merge = rostudio_core::bench::scope("ol_merge");
        let stride = mask.width + 1;
        for (scratch, &(x0, x1, y0, y1)) in extra.iter_mut().zip(&boxes) {
            if x0 > x1 || y0 >= y1 {
                continue;
            }
            for y in y0..y1 {
                let (a, b) = (y * stride + x0, y * stride + x1 + 1);
                let src = &mut scratch.delta[a..b];
                for (d, s) in mask.s.delta[a..b].iter_mut().zip(src.iter()) {
                    *d += *s;
                }
                src.fill(0);
            }
            mask.x0 = mask.x0.min(x0);
            mask.x1 = mask.x1.max(x1);
            mask.y0 = mask.y0.min(y0);
            mask.y1 = mask.y1.max(y1);
        }
        mask
    };
    drop(_mask_scope);
    let _edges_scope = rostudio_core::bench::scope("ol_edges");
    mask.edges()
}

/// The first and last index where two equally long rows differ (None:
/// equal), comparing eight cells at a time.
fn differing_span(a: &[bool], b: &[bool]) -> Option<(usize, usize)> {
    // SAFETY: bool is one byte (0 or 1); the rows are only read.
    let (a, b): (&[u8], &[u8]) = unsafe {
        (std::slice::from_raw_parts(a.as_ptr().cast(), a.len()), std::slice::from_raw_parts(b.as_ptr().cast(), b.len()))
    };
    let n = a.len().min(b.len());
    let word = |s: &[u8], i: usize| u64::from_ne_bytes(s[i..i + 8].try_into().unwrap_or_default());
    let mut i = 0;
    let first = loop {
        if i + 8 <= n {
            if word(a, i) != word(b, i) {
                break (i..i + 8).find(|&k| a[k] != b[k])?;
            }
            i += 8;
        } else {
            break (i..n).find(|&k| a[k] != b[k])?;
        }
    };
    let mut j = n;
    let last = loop {
        if j >= first + 8 {
            if word(a, j - 8) != word(b, j - 8) {
                break (j - 8..j).rev().find(|&k| a[k] != b[k]).unwrap_or(first);
            }
            j -= 8;
        } else {
            break (first..j).rev().find(|&k| a[k] != b[k]).unwrap_or(first);
        }
    };
    Some((first, last))
}

/// Outlines of at least this many triangles rasterize on several threads.
const OUTLINE_PARALLEL_TRIANGLES: usize = 20_000;
/// At most this many (a low-end laptop has four cores; the main thread is one).
const OUTLINE_THREADS: usize = 4;

/// OUTLINE_THREADS, or ROSTUDIO_OUTLINE_THREADS (1..=16, for measuring).
fn outline_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("ROSTUDIO_OUTLINE_THREADS").ok().and_then(|v| v.parse().ok()).map_or(OUTLINE_THREADS, |n: usize| n.clamp(1, 16))
    })
}

/// The box around a triangle list's corners (None: empty or not finite).
fn triangle_bounds(triangles: &[[Vec3; 3]]) -> Option<(Vec3, Vec3)> {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for t in triangles {
        for p in t {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
    }
    (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
}

/// Whether a part's triangles (inside lo..hi in model space) all lie
/// clearly outside one plane of the clip-space frustum. The plane distance
/// is affine in the model-space point, so all eight box corners outside a
/// plane put every point of the box outside it; the margin keeps rounding
/// in the per-triangle test from ever disagreeing.
fn part_outside_frustum(vp: glam::Mat4, xf: Xform, size: Vec3, lo: Vec3, hi: Vec3) -> bool {
    let mut outside = 0b11_1111;
    for i in 0..8 {
        let c = Vec3::new(
            if i & 1 == 0 { lo.x } else { hi.x },
            if i & 2 == 0 { lo.y } else { hi.y },
            if i & 4 == 0 { lo.z } else { hi.z },
        );
        let p = vp * (xf.pos + xf.rot * (c * size)).extend(1.0);
        if !p.is_finite() {
            return false;
        }
        outside &= clip_outcode(p, -1e-3 * (1.0 + p.w.abs()));
        if outside == 0 {
            return false;
        }
    }
    true
}

/// One bit per WGPU clip plane that the point is outside, using the
/// same plane-distance arithmetic as the polygon clipper.
fn clip_outcode(p: glam::Vec4, margin: f32) -> u32 {
    let sides = glam::Vec4::new(p.x + p.w, p.w - p.x, p.y + p.w, p.w - p.y);
    sides.cmplt(glam::Vec4::splat(margin)).bitmask()
        | (u32::from(p.z < margin) << 4)
        | (u32::from(p.w - p.z < margin) << 5)
}

/// SilhouetteMask's buffers. `delta` is all zeros between uses (each use
/// clears the box it wrote).
#[derive(Default)]
struct MaskScratch {
    delta: Vec<i32>,
    full_rows: Vec<bool>,
    covered_span: Vec<(usize, usize)>,
    spans: Vec<(f32, f32)>,
    prev: Vec<bool>,
    cur: Vec<bool>,
    vstart: Vec<usize>,
}

/// Rasterize the union of clipped triangles and emit coverage boundaries only.
/// The boundaries are found in the box the coverage spans touched.
struct SilhouetteMask<'a> {
    rect: Rect, width: usize, height: usize, remaining_rows: usize,
    s: &'a mut MaskScratch,
    /// Rows another rasterizing thread has found full (they are full in
    /// the union too, so this one needn't add to them). Only ever set.
    shared: Option<&'a [std::sync::atomic::AtomicBool]>,
    /// The covered box (empty: no edges; all of them off screen, or no
    /// triangles at all): columns x0..x1, rows y0..y1.
    x0: usize, x1: usize, y0: usize, y1: usize,
}
impl<'a> SilhouetteMask<'a> {
    fn new(rect: Rect, s: &'a mut MaskScratch) -> Self {
        // Fixed viewport budget; work is O(triangles * height + covered box).
        let scale = (1024.0 / rect.width().max(rect.height()).max(1.0)).min(2.0);
        let width = (rect.width() * scale).ceil().max(1.0) as usize;
        let height = (rect.height() * scale).ceil().max(1.0) as usize;
        let n = (width + 1) * height;
        if s.delta.len() < n {
            s.delta.resize(n, 0);
        }
        s.full_rows.clear();
        s.full_rows.resize(height, false);
        s.covered_span.clear();
        s.covered_span.resize(height, (0, 0));
        Self { rect, width, height, remaining_rows: height, s, shared: None, x0: usize::MAX, x1: 0, y0: usize::MAX, y1: 0 }
    }

    /// The mask's height in rows for `rect` (as `new` sizes it).
    fn rows_for(rect: Rect) -> usize {
        let scale = (1024.0 / rect.width().max(rect.height()).max(1.0)).min(2.0);
        (rect.height() * scale).ceil().max(1.0) as usize
    }

    fn row_full(&self, y: usize) -> bool {
        self.s.full_rows[y] || self.shared.is_some_and(|s| s[y].load(std::sync::atomic::Ordering::Relaxed))
    }
    /// Whether everything a part inside lo..hi (model space) could cover is
    /// covered already: on each row its projected box spans, the row is
    /// full or its covered interval holds the box's columns. Only for a
    /// part wholly in front of the camera: then its points project inside
    /// the hull of its box's projected corners, and a pixel of margin on
    /// every side keeps rounding on the safe side. Its triangles would add
    /// nothing to the union (coverage > 0) the edges come from.
    fn rows_covered(&self, vp: Mat4, xf: Xform, size: Vec3, lo: Vec3, hi: Vec3) -> bool {
        if self.remaining_rows == 0 {
            return true;
        }
        let (mut min, mut max) = (glam::Vec2::splat(f32::INFINITY), glam::Vec2::splat(f32::NEG_INFINITY));
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            let p = vp * (xf.pos + xf.rot * (c * size)).extend(1.0);
            if !p.is_finite() || p.w <= 1e-4 {
                return false;
            }
            let q = glam::Vec2::new((p.x / p.w + 1.0) * 0.5 * self.width as f32, (1.0 - p.y / p.w) * 0.5 * self.height as f32);
            min = min.min(q);
            max = max.max(q);
        }
        let from = (min.y.floor() - 1.0).max(0.0) as usize;
        let to = ((max.y.ceil() + 1.0).max(0.0) as usize).min(self.height);
        let x0 = (min.x.floor() - 1.0).max(0.0) as usize;
        let x1 = ((max.x.ceil() + 1.0).max(0.0) as usize).min(self.width);
        (from..to).all(|y| {
            let span = self.s.covered_span[y];
            self.row_full(y) || (span.0 != span.1 && span.0 <= x0 && span.1 >= x1)
        })
    }

    fn triangle(&mut self, tri: [glam::Vec4; 3]) {
        if self.remaining_rows == 0 || tri.iter().any(|p| !p.is_finite()) { return; }
        let distance = |plane: usize, p: glam::Vec4| match plane {
            0 => p.x+p.w, 1 => p.w-p.x, 2 => p.y+p.w,
            3 => p.w-p.y, 4 => p.z, _ => p.w-p.z,
        };
        let [a, b, c] = tri.map(|p| clip_outcode(p, 0.0));
        if a & b & c != 0 {
            return;
        }
        // WGPU homogeneous frustum, including the near plane, before divide
        // (a triangle clipped by 6 planes has at most 9 corners).
        let mut poly = [glam::Vec4::ZERO; 9];
        let mut len = 3;
        poly[..3].copy_from_slice(&tri);
        if a | b | c != 0 {
            for plane in 0..6 {
                if poly[..len].iter().all(|p| distance(plane, *p) >= 0.0) { continue; }
                let mut clipped = [glam::Vec4::ZERO; 9];
                let mut n = 0;
                for i in 0..len {
                    let a=poly[i]; let b=poly[(i+1)%len];
                    let da=distance(plane, a); let db=distance(plane, b);
                    if da >= 0.0 && n < 9 { clipped[n] = a; n += 1; }
                    if (da >= 0.0) != (db >= 0.0) && n < 9 { clipped[n] = a+(b-a)*(da/(da-db)); n += 1; }
                }
                poly=clipped; len=n;
                if len<3 { return; }
            }
        }
        let mut points = [egui::Pos2::ZERO; 9];
        for (q, p) in points.iter_mut().zip(&poly[..len]) {
            *q = egui::pos2((p.x/p.w+1.0)*0.5*self.width as f32, (1.0-p.y/p.w)*0.5*self.height as f32);
        }
        let points = &points[..len];
        let lo=points.iter().map(|p| p.y).fold(f32::INFINITY,f32::min).max(0.0) as usize;
        let hi=points.iter().map(|p| p.y).fold(0.0,f32::max).ceil().min(self.height as f32) as usize;
        if hi <= lo { return; }
        // Each convex polygon edge contributes a linear x intersection. Compute
        // slopes once, and step them rather than divide for every row.
        let shared = self.shared;
        let spans = &mut self.s.spans;
        spans.clear();
        spans.resize(hi-lo, (f32::INFINITY, f32::NEG_INFINITY));
        for i in 0..points.len() {
            let mut a=points[i]; let mut b=points[(i+1)%points.len()];
            if a.y > b.y { std::mem::swap(&mut a,&mut b); }
            if a.y == b.y { continue; }
            let start=(a.y-0.5).ceil().clamp(lo as f32,hi as f32) as usize;
            let end=(b.y-0.5).ceil().clamp(lo as f32,hi as f32) as usize;
            let slope=(b.x-a.x)/(b.y-a.y);
            for y in start..end {
                if self.s.full_rows[y] || shared.is_some_and(|s| s[y].load(std::sync::atomic::Ordering::Relaxed)) { continue; }
                let x=a.x+slope*(y as f32+0.5-a.y);
                spans[y-lo].0=spans[y-lo].0.min(x);
                spans[y-lo].1=spans[y-lo].1.max(x);
            }
        }
        for y in lo..hi {
            if self.row_full(y) { continue; }
            let (left,right)=self.s.spans[y-lo];
            if left <= right {
                let start=(left-0.5).ceil().clamp(0.0,self.width as f32) as usize;
                let end=(right-0.5).ceil().clamp(0.0,self.width as f32) as usize;
                self.s.delta[y*(self.width+1)+start]+=1;
                self.s.delta[y*(self.width+1)+end]-=1;
                // (the box holds every delta written, so edges() can clear it)
                self.x0=self.x0.min(start); self.x1=self.x1.max(end);
                self.y0=self.y0.min(y); self.y1=self.y1.max(y+1);
                // A conservative connected covered interval permits saturation
                // across adjacent triangles. Disconnected spans never bridge gaps.
                let span=&mut self.s.covered_span[y];
                if span.0 == span.1 { *span=(start,end); }
                else if start <= span.1 && end >= span.0 {
                    span.0=span.0.min(start); span.1=span.1.max(end);
                }
                if span.0 == 0 && span.1 == self.width {
                    self.s.full_rows[y]=true;
                    self.remaining_rows-=1;
                    if let Some(s) = self.shared {
                        s[y].store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        }
    }

    /// The coverage boundaries as line segments: horizontal ones row by row,
    /// then vertical ones column by column (one pass over the covered box).
    fn edges(self) -> Vec<[Pos2;2]> {
        let (x0, x1, y0, y1) = (self.x0, self.x1, self.y0, self.y1);
        if x0 > x1 || y0 >= y1 {
            return Vec::new();
        }
        let (w, h, rect) = (self.width, self.height, self.rect);
        let s = self.s;
        let stride = w + 1;
        let point=|x: usize,y: usize| rect.min+egui::vec2(x as f32/w as f32*rect.width(),y as f32/h as f32*rect.height());
        let bw = x1 - x0;
        s.prev.clear(); s.prev.resize(bw, false);
        s.cur.clear(); s.cur.resize(bw, false);
        s.vstart.clear(); s.vstart.resize(bw + 1, usize::MAX);
        let mut horizontal = Vec::new();
        let mut vertical: Vec<(usize, usize, [Pos2; 2])> = Vec::new();
        for y in y0..=y1 {
            // Row y's coverage (none past the box), clearing its deltas.
            if y < y1 {
                let row = &mut s.delta[y*stride + x0..=y*stride + x1];
                let mut coverage = 0;
                for (c, d) in s.cur.iter_mut().zip(row.iter()) { coverage += *d; *c = coverage > 0; }
                row.fill(0);
            } else {
                s.cur.fill(false);
            }
            // Only columns where row y differs from row y-1 can start or end
            // a boundary: elsewhere both rows, and so the horizontal (none)
            // and vertical boundaries (as last row), are the same.
            let Some((first, last)) = differing_span(&s.prev, &s.cur) else {
                std::mem::swap(&mut s.prev, &mut s.cur);
                continue;
            };
            // Horizontal boundaries on line y: row y-1 against row y.
            let mut start = None;
            for x in first..=last + 1 {
                let boundary = x < bw && s.prev[x] != s.cur[x];
                if boundary { start.get_or_insert(x); }
                else if let Some(a) = start.take() { horizontal.push([point(x0 + a, y), point(x0 + x, y)]); }
            }
            // Vertical boundaries on column x within row y: x-1 against x.
            for x in first..=last + 1 {
                let boundary = y < y1 && (x > 0 && s.cur[x-1]) != (x < bw && s.cur[x]);
                if boundary {
                    if s.vstart[x] == usize::MAX { s.vstart[x] = y; }
                } else if s.vstart[x] != usize::MAX {
                    let a = std::mem::replace(&mut s.vstart[x], usize::MAX);
                    vertical.push((x, a, [point(x0 + x, a), point(x0 + x, y)]));
                }
            }
            std::mem::swap(&mut s.prev, &mut s.cur);
        }
        vertical.sort_unstable_by_key(|v| (v.0, v.1));
        horizontal.extend(vertical.into_iter().map(|v| v.2));
        horizontal
    }
}

#[cfg(test)]
mod outline_tests {
    use super::*;

    // The silhouette mask before it reused its buffers and scanned only the
    // covered box: the new one must give the same edges in the same order.
    /// Rasterize the union of clipped triangles and emit coverage boundaries only.
    struct RefMask {
        rect: Rect, width: usize, height: usize, delta: Vec<i64>, full_rows: Vec<bool>, covered_span: Vec<(usize,usize)>, remaining_rows: usize,
        /// Whether any triangle covered a pixel: without one the mask is empty
        /// and has no edges (all of them off screen, or no triangles at all).
        covered: bool,
    }
    impl RefMask {
        fn new(rect: Rect) -> Self {
            // Fixed viewport budget; work is O(triangles * height + width * height).
            let scale = (1024.0 / rect.width().max(rect.height()).max(1.0)).min(2.0);
            let width = (rect.width() * scale).ceil().max(1.0) as usize;
            let height = (rect.height() * scale).ceil().max(1.0) as usize;
            Self { rect, width, height, delta: vec![0; (width + 1) * height], full_rows: vec![false; height], covered_span: vec![(0,0); height], remaining_rows: height, covered: false }
        }
        fn triangle(&mut self, tri: [glam::Vec4; 3]) {
            if self.remaining_rows == 0 || tri.iter().any(|p| !p.is_finite()) { return; }
            let mut poly = tri.to_vec();
            // WGPU homogeneous frustum, including the near plane, before divide.
            for plane in 0..6 {
                let distance = |p: glam::Vec4| match plane {
                    0 => p.x+p.w, 1 => p.w-p.x, 2 => p.y+p.w,
                    3 => p.w-p.y, 4 => p.z, _ => p.w-p.z,
                };
                if poly.iter().all(|p| distance(*p) >= 0.0) { continue; }
                let mut clipped = Vec::with_capacity(9);
                for i in 0..poly.len() {
                    let a=poly[i]; let b=poly[(i+1)%poly.len()];
                    let da=distance(a); let db=distance(b);
                    if da >= 0.0 { clipped.push(a); }
                    if (da >= 0.0) != (db >= 0.0) { clipped.push(a+(b-a)*(da/(da-db))); }
                }
                poly=clipped;
                if poly.len()<3 { return; }
            }
            let points: Vec<_> = poly.iter().map(|p| egui::pos2(
                (p.x/p.w+1.0)*0.5*self.width as f32,
                (1.0-p.y/p.w)*0.5*self.height as f32)).collect();
            let lo=points.iter().map(|p| p.y).fold(f32::INFINITY,f32::min).max(0.0) as usize;
            let hi=points.iter().map(|p| p.y).fold(0.0,f32::max).ceil().min(self.height as f32) as usize;
            // Each convex polygon edge contributes a linear x intersection. Compute
            // slopes once, and step them rather than divide for every row.
            let mut spans = vec![(f32::INFINITY, f32::NEG_INFINITY); hi-lo];
            for i in 0..points.len() {
                let mut a=points[i]; let mut b=points[(i+1)%points.len()];
                if a.y > b.y { std::mem::swap(&mut a,&mut b); }
                if a.y == b.y { continue; }
                let start=(a.y-0.5).ceil().clamp(lo as f32,hi as f32) as usize;
                let end=(b.y-0.5).ceil().clamp(lo as f32,hi as f32) as usize;
                let slope=(b.x-a.x)/(b.y-a.y);
                for y in start..end {
                    if self.full_rows[y] { continue; }
                    let x=a.x+slope*(y as f32+0.5-a.y);
                    spans[y-lo].0=spans[y-lo].0.min(x);
                    spans[y-lo].1=spans[y-lo].1.max(x);
                }
            }
            for y in lo..hi {
                if self.full_rows[y] { continue; }
                let (left,right)=spans[y-lo];
                if left <= right {
                    let start=(left-0.5).ceil().clamp(0.0,self.width as f32) as usize;
                    let end=(right-0.5).ceil().clamp(0.0,self.width as f32) as usize;
                    self.delta[y*(self.width+1)+start]+=1;
                    self.delta[y*(self.width+1)+end]-=1;
                    self.covered |= start < end;
                    // A conservative connected covered interval permits saturation
                    // across adjacent triangles. Disconnected spans never bridge gaps.
                    let span=&mut self.covered_span[y];
                    if span.0 == span.1 { *span=(start,end); }
                    else if start <= span.1 && end >= span.0 {
                        span.0=span.0.min(start); span.1=span.1.max(end);
                    }
                    if span.0 == 0 && span.1 == self.width {
                        self.full_rows[y]=true;
                        self.remaining_rows-=1;
                    }
                }
            }
        }

        fn edges(mut self) -> Vec<[Pos2;2]> {
            if !self.covered {
                return Vec::new();
            }
            for y in 0..self.height {
                let mut coverage=0;
                for x in 0..self.width { let i=y*(self.width+1)+x; coverage+=self.delta[i]; self.delta[i]=i64::from(coverage>0); }
            }
            let filled=|x: usize,y: usize| self.delta[y*(self.width+1)+x]>0;
            let point=|x: usize,y: usize| self.rect.min+egui::vec2(x as f32/self.width as f32*self.rect.width(),y as f32/self.height as f32*self.rect.height());
            let mut edges=Vec::new();
            // Join collinear boundary pixels so antialiased line caps do not
            // produce a dotted outline on straight edges.
            for y in 0..=self.height {
                let mut start=None;
                for x in 0..=self.width {
                    let boundary=x<self.width && ((y>0 && filled(x,y-1)) != (y<self.height && filled(x,y)));
                    if boundary { start.get_or_insert(x); }
                    else if let Some(a)=start.take() { edges.push([point(a,y),point(x,y)]); }
                }
            }
            for x in 0..=self.width {
                let mut start=None;
                for y in 0..=self.height {
                    let boundary=y<self.height && ((x>0 && filled(x-1,y)) != (x<self.width && filled(x,y)));
                    if boundary { start.get_or_insert(y); }
                    else if let Some(a)=start.take() { edges.push([point(x,a),point(x,y)]); }
                }
            }
            edges
        }
    }

    fn rng(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f32) / (1u64 << 31) as f32
    }

    #[test]
    fn bounded_mask_matches_full_scan() {
        let mut seed = 7u64;
        let mut scratch = MaskScratch::default();
        let mut with_edges = 0;
        for case in 0..300 {
            let rect = match case % 4 {
                0 => Rect::from_min_size(egui::pos2(10.0, 50.0), egui::vec2(952.0, 569.0)),
                1 => Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1930.0, 1010.0)),
                2 => Rect::from_min_size(egui::pos2(3.0, 7.0), egui::vec2(300.0, 700.0)),
                _ => Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(64.0, 40.0)),
            };
            let mut old = RefMask::new(rect);
            let mut new = SilhouetteMask::new(rect, &mut scratch);
            // A cluster of triangles somewhere (often partly off screen, some behind the camera).
            let n = 1 + (rng(&mut seed) * 60.0) as usize;
            let (cx, cy, r) = (rng(&mut seed) * 3.0 - 1.5, rng(&mut seed) * 3.0 - 1.5, rng(&mut seed) * 1.2 + 0.01);
            for _ in 0..n {
                let tri = [0, 1, 2].map(|_| {
                    let w = rng(&mut seed) * 2.0 + 0.2;
                    let z = rng(&mut seed) * 1.4 - 0.2;
                    glam::Vec4::new((cx + (rng(&mut seed) - 0.5) * r) * w, (cy + (rng(&mut seed) - 0.5) * r) * w, z * w, w)
                });
                old.triangle(tri);
                new.triangle(tri);
            }
            let (a, b) = (old.edges(), new.edges());
            with_edges += usize::from(!a.is_empty());
            assert_eq!(a, b, "case {case}");
        }
        assert!(with_edges > 150, "most cases draw an outline ({with_edges})");
        assert!(scratch.delta.iter().all(|d| *d == 0), "the scratch buffer is left clear");
    }

    // A part the frustum test skips draws nothing on its own: skipping it
    // can't change an outline.
    #[test]
    fn skipped_parts_draw_nothing() {
        let mut seed = 5u64;
        let (mut scratch, mut extra) = (MaskScratch::default(), Vec::new());
        let cube = rostudio_render::render::outline_triangles(rostudio_render::render::MeshKind::Block);
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(952.0, 569.0));
        let (mut skipped, mut drawn) = (0, 0);
        for _ in 0..4000 {
            let eye = Vec3::new(rng(&mut seed) * 40.0 - 20.0, rng(&mut seed) * 20.0, 30.0);
            let view = Mat4::look_at_rh(eye, Vec3::new(rng(&mut seed) * 20.0 - 10.0, 0.0, 0.0), Vec3::Y);
            let vp = Mat4::perspective_rh(1.2, rect.width() / rect.height(), 0.1, 300.0) * view;
            let pos = Vec3::new(rng(&mut seed) * 400.0 - 200.0, rng(&mut seed) * 100.0 - 50.0, rng(&mut seed) * 400.0 - 200.0);
            let rot = Mat3::from_euler(glam::EulerRot::YXZ, rng(&mut seed) * 6.0, rng(&mut seed) * 6.0, rng(&mut seed) * 6.0);
            let size = Vec3::new(rng(&mut seed) * 30.0 + 0.1, rng(&mut seed) * 30.0 + 0.1, rng(&mut seed) * 30.0 + 0.1);
            let xf = Xform { pos, rot };
            let (lo, hi) = triangle_bounds(cube).unwrap();
            let edges = union_edges(rect, vp, &[(std::sync::Arc::new(IndexedTris::new(cube)), xf, size)], &mut scratch, &mut extra, 1);
            if part_outside_frustum(vp, xf, size, lo, hi) {
                skipped += 1;
                assert!(edges.is_empty(), "a skipped part drew {} edges", edges.len());
            } else {
                drawn += usize::from(!edges.is_empty());
            }
        }
        assert!(skipped > 500 && drawn > 200, "both kinds happen ({skipped} skipped, {drawn} drawn)");
    }

    #[test]
    fn differing_span_matches_a_plain_scan() {
        let mut seed = 9u64;
        for n in [0usize, 1, 7, 8, 9, 15, 16, 17, 63, 64, 65, 300] {
            for _ in 0..200 {
                let a: Vec<bool> = (0..n).map(|_| rng(&mut seed) < 0.5).collect();
                let mut b = a.clone();
                let flips = (rng(&mut seed) * 4.0) as usize;
                for _ in 0..flips {
                    if n > 0 {
                        let k = ((rng(&mut seed) * n as f32) as usize).min(n - 1);
                        b[k] = !b[k];
                    }
                }
                let first = a.iter().zip(&b).position(|(x, y)| x != y);
                let want = first.map(|f| (f, n - 1 - a.iter().zip(&b).rev().position(|(x, y)| x != y).unwrap()));
                assert_eq!(differing_span(&a, &b), want, "n {n}");
            }
        }
    }

    // Behind a covering ground and wall, a small part's rows are all full
    // (and it is skipped), while one reaching into the sky's rows is not.
    #[test]
    fn covered_rows_skip_parts() {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(952.0, 569.0));
        let vp = Mat4::perspective_rh(1.2, rect.width() / rect.height(), 0.1, 1000.0)
            * Mat4::look_at_rh(Vec3::new(0.0, 5.0, 60.0), Vec3::new(0.0, -10.0, 0.0), Vec3::Y);
        let cube = rostudio_render::render::outline_triangles(rostudio_render::render::MeshKind::Block);
        let ground = IndexedTris::new(cube);
        let mut scratch = MaskScratch::default();
        let mut mask = SilhouetteMask::new(rect, &mut scratch);
        for t in &ground.corners {
            let xf = Xform { pos: Vec3::new(0.0, -12.0, 0.0), rot: Mat3::IDENTITY };
            mask.triangle(t.map(|i| vp * (xf.pos + xf.rot * (ground.points[i as usize] * Vec3::new(4000.0, 1.0, 4000.0))).extend(1.0)));
        }
        let (lo, hi) = ground.bounds.unwrap();
        let near_ground = Xform { pos: Vec3::new(3.0, -10.0, 20.0), rot: Mat3::IDENTITY };
        assert!(mask.rows_covered(vp, near_ground, Vec3::ONE, lo, hi), "a small part low in the view");
        let tower = Xform { pos: Vec3::new(3.0, 40.0, 0.0), rot: Mat3::IDENTITY };
        assert!(!mask.rows_covered(vp, tower, Vec3::new(1.0, 100.0, 1.0), lo, hi), "a tower into the sky");
        let behind = Xform { pos: Vec3::new(0.0, 5.0, 80.0), rot: Mat3::IDENTITY };
        assert!(!mask.rows_covered(vp, behind, Vec3::splat(4.0), lo, hi), "a part behind the camera is never judged");
        let _ = mask.edges();
    }

    // Rasterizing a big outline on several threads gives the same edges, in
    // the same order, as one thread, and leaves every buffer clear.
    #[test]
    fn threaded_union_matches_one_thread() {
        let mut seed = 11u64;
        let (mut one, mut one_extra) = (MaskScratch::default(), Vec::new());
        let (mut many, mut many_extra) = (MaskScratch::default(), Vec::new());
        let cube = rostudio_render::render::outline_triangles(rostudio_render::render::MeshKind::Block);
        let mut with_edges = 0;
        for case in 0..40 {
            let rect = match case % 3 {
                0 => Rect::from_min_size(egui::pos2(10.0, 50.0), egui::vec2(952.0, 569.0)),
                1 => Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1930.0, 1010.0)),
                _ => Rect::from_min_size(egui::pos2(3.0, 7.0), egui::vec2(300.0, 700.0)),
            };
            let eye = Vec3::new(rng(&mut seed) * 40.0 - 20.0, rng(&mut seed) * 20.0, 60.0);
            let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
            let proj = Mat4::perspective_rh(1.2, rect.width() / rect.height(), 0.1, 1000.0);
            let vp = proj * view;
            let n = 1 + (rng(&mut seed) * 400.0) as usize;
            let mut jobs: Vec<OutlineJob> = (0..n)
                .map(|i| {
                    let pos = Vec3::new(rng(&mut seed) * 120.0 - 60.0, rng(&mut seed) * 30.0 - 10.0, rng(&mut seed) * 120.0 - 80.0);
                    let rot = Mat3::from_euler(glam::EulerRot::YXZ, rng(&mut seed) * 6.0, rng(&mut seed) * 6.0, rng(&mut seed) * 6.0);
                    let size = Vec3::new(rng(&mut seed) * 8.0 + 0.2, rng(&mut seed) * 8.0 + 0.2, rng(&mut seed) * 8.0 + 0.2);
                    // Some free triangles too (open shapes, overlapping).
                    let tris: Vec<[Vec3; 3]> = if i % 5 == 0 {
                        (0..8).map(|_| [0, 1, 2].map(|_| Vec3::new(rng(&mut seed) - 0.5, rng(&mut seed) - 0.5, rng(&mut seed) - 0.5))).collect()
                    } else {
                        cube.to_vec()
                    };
                    let tris = if i % 2 == 0 { IndexedTris::new(&tris) } else { IndexedTris::unshared(&tris) };
                    (std::sync::Arc::new(tris), Xform { pos, rot }, size)
                })
                .collect();
            // Often a big ground and wall first, so whole rows fill up and
            // later parts are skipped (rows_covered).
            if case % 2 == 0 {
                for (pos, size) in [(Vec3::new(0.0, -12.0, 0.0), Vec3::new(4000.0, 1.0, 4000.0)), (Vec3::new(0.0, 0.0, -150.0), Vec3::new(4000.0, 300.0, 1.0))] {
                    jobs.insert(0, (std::sync::Arc::new(IndexedTris::new(cube)), Xform { pos, rot: Mat3::IDENTITY }, size));
                }
            }
            let a = union_edges(rect, vp, &jobs, &mut one, &mut one_extra, 1);
            // The way it was drawn before: each triangle's corners projected on their own.
            let mut plain = SilhouetteMask::new(rect, &mut many);
            for (tris, xf, size) in &jobs {
                for c in &tris.corners {
                    let t = c.map(|i| tris.points[i as usize]);
                    plain.triangle(t.map(|p| vp * (xf.pos + xf.rot * (p * *size)).extend(1.0)));
                }
            }
            assert_eq!(a, plain.edges(), "case {case}: shared corners");
            for threads in [2, 3, 4] {
                let b = union_edges(rect, vp, &jobs, &mut many, &mut many_extra, threads);
                assert_eq!(a, b, "case {case}, {threads} threads");
            }
            with_edges += usize::from(!a.is_empty());
        }
        assert!(with_edges > 30, "most cases draw an outline ({with_edges})");
        for s in std::iter::once(&many).chain(&many_extra).chain(std::iter::once(&one)) {
            assert!(s.delta.iter().all(|d| *d == 0), "buffers are left clear");
        }
    }
}

/// Candidate snap line along one screen axis: `(coordinate, is_parent_line, orthogonal_span)`.
type SnapCandidate = (f32, bool, (f32, f32));

fn collect_gui_snap_candidates(parent: Rect, siblings: &[Rect]) -> (Vec<SnapCandidate>, Vec<SnapCandidate>) {
    let mut xs = Vec::with_capacity(3 + siblings.len() * 3);
    let mut ys = Vec::with_capacity(3 + siblings.len() * 3);
    let py = (parent.top(), parent.bottom());
    let px = (parent.left(), parent.right());
    xs.extend([(parent.center().x, true, py), (parent.left(), true, py), (parent.right(), true, py)]);
    ys.extend([(parent.center().y, true, px), (parent.top(), true, px), (parent.bottom(), true, px)]);
    for sr in siblings {
        let sy = (sr.top(), sr.bottom());
        let sx = (sr.left(), sr.right());
        xs.extend([(sr.left(), false, sy), (sr.center().x, false, sy), (sr.right(), false, sy)]);
        ys.extend([(sr.top(), false, sx), (sr.center().y, false, sx), (sr.bottom(), false, sx)]);
    }
    (xs, ys)
}

impl Editor {
    /// True when the 2D GUI overlay is enabled and any selected instance belongs to StarterGui / 2D UI.
    fn is_editing_2d_gui(&self) -> bool {
        if !self.ui.show_gui {
            return false;
        }
        self.game.doc.selection.iter().any(|&r| {
            self.game.doc.class_of(r).is_some_and(|class| {
                let cs = class.as_str();
                cs == "StarterGui"
                    || rostudio_core::doc::is_a(cs, "GuiBase2d")
                    || rostudio_core::doc::is_a(cs, "UIBase")
            })
        })
    }

    /// Cached oriented screen-space boxes for all currently selected `GuiObject`s.
    fn selected_gui_objects_oriented(&self, viewport: Rect) -> Vec<(Ref, OrientedBox)> {
        use std::cell::RefCell;
        use std::hash::Hasher;
        type GuiBoxCacheKey = (u64, u64, usize, u64, [u32; 4]);
        thread_local! {
            static GUI_BOX_CACHE: RefCell<Option<(GuiBoxCacheKey, Vec<(Ref, OrientedBox)>)>> =
                const { RefCell::new(None) };
        }
        let mut hasher = rustc_hash::FxHasher::default();
        for &r in &self.game.doc.selection {
            hasher.write_usize(format!("{r:?}").len());
            if let Some(inst) = self.game.doc.dom.get_by_ref(r) {
                hasher.write(inst.name.as_bytes());
            }
        }
        let key: GuiBoxCacheKey = (
            self.game.doc.id,
            self.game.doc.journal_end(),
            self.game.doc.selection.len(),
            hasher.finish(),
            [
                viewport.min.x.to_bits(),
                viewport.min.y.to_bits(),
                viewport.max.x.to_bits(),
                viewport.max.y.to_bits(),
            ],
        );
        if let Some(cached) = GUI_BOX_CACHE.with(|slot| {
            slot.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, v)| v.clone())
        }) {
            return cached;
        }
        let computed = self.selected_gui_objects_oriented_uncached(viewport);
        GUI_BOX_CACHE.with(|slot| *slot.borrow_mut() = Some((key, computed.clone())));
        computed
    }

    fn selected_gui_objects_oriented_uncached(&self, viewport: Rect) -> Vec<(Ref, OrientedBox)> {
        if self.game.is_playing() || !self.ui.show_gui || self.game.doc.selection.is_empty() {
            return Vec::new();
        }
        let screen_rect = rostudio_engine::gui::Gui::active_screen_rect(viewport, false);
        let mut boxes = Vec::new();
        for &r in &self.game.doc.selection {
            if !self
                .game
                .doc
                .class_of(r)
                .is_some_and(|c| rostudio_core::doc::is_a(c.as_str(), "GuiObject"))
            {
                continue;
            }
            if let Some((center, size, rot_deg, quad)) = self.game.gui.oriented_rect_of(r, screen_rect) {
                boxes.push((r, OrientedBox::from_parts(center, size, rot_deg, quad)));
            }
        }
        boxes
    }

    /// Returns the single selected `GuiObject` and its screen-space box when selection cardinality is 1.
    fn selected_gui_overlay_box(&self, viewport: Rect) -> Option<(Ref, OrientedBox)> {
        let mut items = self.selected_gui_objects_oriented(viewport);
        (items.len() == 1).then(|| items.pop()).flatten()
    }

    /// Checks sibling `UILayout` instances under `r`'s parent to determine `(pos_locked, size_locked)`.
    fn gui_layout_locks(&self, r: Ref) -> (bool, bool) {
        let Some(parent_ref) = self
            .game
            .doc
            .dom
            .get_by_ref(r)
            .map(|inst| inst.parent())
            .filter(|p| p.is_some())
        else {
            return (false, false);
        };
        let Some(parent_inst) = self.game.doc.dom.get_by_ref(parent_ref) else {
            return (false, false);
        };
        let mut lock_pos = false;
        let mut lock_size = false;
        for &sibling in parent_inst.children() {
            match self.game.doc.class_of(sibling).as_deref() {
                Some("UIListLayout") => lock_pos = true,
                Some("UIGridLayout" | "UIPageLayout" | "UITableLayout") => {
                    lock_pos = true;
                    lock_size = true;
                }
                _ => {}
            }
        }
        (lock_pos, lock_size)
    }

    /// Resolves the enclosing `GuiObject` box when a single non-GuiObject `UIBase` modifier is selected.
    fn selected_gui_modifier_host_box(&self, viewport: Rect) -> Option<(Ref, OrientedBox)> {
        if self.game.is_playing() || !self.ui.show_gui || self.game.doc.selection.len() != 1 {
            return None;
        }
        let sel = self.game.doc.selection[0];
        let cls = self.game.doc.class_of(sel)?;
        if rostudio_core::doc::is_a(cls.as_str(), "GuiObject")
            || !rostudio_core::doc::is_a(cls.as_str(), "UIBase")
        {
            return None;
        }
        let screen_rect = rostudio_engine::gui::Gui::active_screen_rect(viewport, false);
        let mut parent = self.game.doc.dom.get_by_ref(sel).map(|i| i.parent());
        for _ in 0..32 {
            let Some(p) = parent.filter(|r| r.is_some()) else {
                break;
            };
            if self
                .game
                .doc
                .class_of(p)
                .is_some_and(|c| rostudio_core::doc::is_a(&c, "GuiObject"))
            {
                return self.game.gui.oriented_rect_of(p, screen_rect).map(|(c, sz, rot, quad)| {
                    (p, OrientedBox::from_parts(c, sz, rot, quad))
                });
            }
            parent = self.game.doc.dom.get_by_ref(p).map(|i| i.parent());
        }
        None
    }

    /// Hit-tests the active single-object 2D GUI overlay handles at `pos`.
    fn gui_overlay_handle_at(&self, viewport: Rect, pos: Pos2) -> Option<GuiHandle> {
        let (r, ob) = self.selected_gui_overlay_box(viewport)?;
        let (pos_locked, size_locked) = self.gui_layout_locks(r);
        let anchor = match self.game.doc.prop(r, "AnchorPoint") {
            Some(Variant::Vector2(v)) => Vec2::new(v.x, v.y),
            _ => Vec2::ZERO,
        };
        gui_overlay_handle_at_box(ob, viewport, pos, pos_locked, size_locked, anchor, gui_precise_pointer())
    }

    /// Collects visible unselected sibling `GuiObject` rects for alignment snap guides.
    fn gui_sibling_rects(&self, r: Ref, viewport: Rect) -> Vec<Rect> {
        let Some(parent_ref) = self.game.doc.dom.get_by_ref(r).map(|i| i.parent()) else {
            return Vec::new();
        };
        let Some(parent_inst) = self.game.doc.dom.get_by_ref(parent_ref) else {
            return Vec::new();
        };
        let screen_rect = rostudio_engine::gui::Gui::active_screen_rect(viewport, false);
        parent_inst
            .children()
            .iter()
            .copied()
            .filter(|&sib| sib != r && !self.game.doc.selection.contains(&sib))
            .filter_map(|sib| self.game.gui.rect_of(sib, screen_rect).filter(|sr| sr.is_positive()))
            .collect()
    }

    /// Processes 2D move, resize, rotate, and anchor-point drags for selected `GuiObject`s in Edit mode.
    /// Returns `true` when the 2D GUI overlay consumes the pointer gesture.
    fn update_gui_2d_drag(
        &mut self,
        ctx: &egui::Context,
        viewport: Rect,
        resp: &egui::Response,
        pointer: Option<Pos2>,
    ) -> bool {
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
        let drag_started = resp.drag_started_by(PointerButton::Primary);

        // Allow direct press-and-drag selection of an unselected GuiObject when no modifier is held.
        if should_init_gui_drag(primary_pressed, drag_started) && self.ui.show_gui {
            let has_mod = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command || i.modifiers.shift);
            if !has_mod {
                if let Some(origin) = ctx.input(|i| i.pointer.press_origin()).or(pointer) {
                    let current_sel = self.selected_gui_objects_oriented(viewport);
                    let hits_existing = self.gui_overlay_handle_at(viewport, origin).is_some()
                        || current_sel.iter().any(|(_, ob)| ob.contains(origin));
                    if !hits_existing {
                        if let Some(hit) = self.game.gui.object_at(origin) {
                            self.select(vec![hit]);
                        }
                    }
                }
            }
        }

        let selected = self.selected_gui_objects_oriented(viewport);
        if selected.is_empty() {
            if gui_drag_active() {
                self.finish_gui_2d_drag();
            }
            return false;
        }

        if should_init_gui_drag(primary_pressed, drag_started) {
            if let Some(origin) = ctx.input(|i| i.pointer.press_origin()).or(pointer) {
                let target = if selected.len() == 1 {
                    let (r, ob) = selected[0];
                    let (pos_locked, _) = self.gui_layout_locks(r);
                    self.gui_overlay_handle_at(viewport, origin)
                        .or_else(|| (!pos_locked && ob.contains(origin)).then_some(GuiHandle::Move))
                        .map(|h| (r, ob, h))
                } else {
                    let group_bounds = selected
                        .iter()
                        .fold(Rect::NOTHING, |acc, (_, ob)| acc.union(ob.aabb()));
                    let direct_hit = selected.iter().copied().find(|(_, ob)| ob.contains(origin));
                    if direct_hit.is_some() || group_bounds.contains(origin) {
                        direct_hit
                            .filter(|(r, _)| !self.gui_layout_locks(*r).0)
                            .or_else(|| selected.iter().copied().find(|(r, _)| !self.gui_layout_locks(*r).0))
                            .map(|(r, ob)| (r, ob, GuiHandle::Move))
                    } else {
                        None
                    }
                };

                if let Some((r, ob, handle)) = target {
                    let zero_udim2 = || {
                        rbx_dom_weak::types::UDim2::new(
                            rbx_dom_weak::types::UDim::new(0.0, 0),
                            rbx_dom_weak::types::UDim::new(0.0, 0),
                        )
                    };
                    let orig_pos = match self.game.doc.prop(r, "Position") {
                        Some(Variant::UDim2(u)) => u,
                        _ => zero_udim2(),
                    };
                    let orig_size = match self.game.doc.prop(r, "Size") {
                        Some(Variant::UDim2(u)) => u,
                        _ => rbx_dom_weak::types::UDim2::new(
                            rbx_dom_weak::types::UDim::new(0.0, ob.size.x.round() as i32),
                            rbx_dom_weak::types::UDim::new(0.0, ob.size.y.round() as i32),
                        ),
                    };
                    let orig_rot = match self.game.doc.prop(r, "Rotation") {
                        Some(Variant::Float32(f)) => f,
                        Some(Variant::Float64(f)) => f as f32,
                        _ => 0.0,
                    };
                    let anchor = match self.game.doc.prop(r, "AnchorPoint") {
                        Some(Variant::Vector2(v)) => Vec2::new(v.x, v.y),
                        _ => Vec2::ZERO,
                    };
                    let disp_scale = rostudio_engine::gui::Gui::active_display_scale(viewport, false);
                    let parent_rect = self.game.gui.parent_rect_of(&self.game.doc, r, viewport);
                    let ui_scale = self.game.gui.ancestor_ui_scale(&self.game.doc, r) * disp_scale;

                    let mut extras = Vec::new();
                    if handle == GuiHandle::Move {
                        for &(other_r, _) in &selected {
                            if other_r == r || self.gui_layout_locks(other_r).0 {
                                continue;
                            }
                            // Omit descendants of another selected GuiObject to prevent double translation.
                            let mut ancestor = self
                                .game
                                .doc
                                .dom
                                .get_by_ref(other_r)
                                .map(|i| i.parent())
                                .unwrap_or(Ref::none());
                            let mut has_selected_gui_ancestor = false;
                            while ancestor.is_some() {
                                if self.game.doc.selection.contains(&ancestor)
                                    && self
                                        .game
                                        .doc
                                        .class_of(ancestor)
                                        .is_some_and(|c| rostudio_core::doc::is_a(&c, "GuiObject"))
                                {
                                    has_selected_gui_ancestor = true;
                                    break;
                                }
                                ancestor = self
                                    .game
                                    .doc
                                    .dom
                                    .get_by_ref(ancestor)
                                    .map(|i| i.parent())
                                    .unwrap_or(Ref::none());
                            }
                            if has_selected_gui_ancestor {
                                continue;
                            }
                            let ep = match self.game.doc.prop(other_r, "Position") {
                                Some(Variant::UDim2(u)) => u,
                                _ => zero_udim2(),
                            };
                            extras.push(GuiMultiDragItem {
                                r: other_r,
                                orig_pos: ep,
                                parent_rect: self.game.gui.parent_rect_of(&self.game.doc, other_r, viewport),
                                ui_scale: self.game.gui.ancestor_ui_scale(&self.game.doc, other_r) * disp_scale,
                            });
                        }
                    }

                    GUI_DRAG.with(|cell| {
                        *cell.borrow_mut() = Some(GuiDragState {
                            r,
                            handle,
                            start_pointer: origin,
                            orig_pos,
                            orig_size,
                            orig_rot,
                            parent_rect,
                            ui_scale,
                            anchor,
                            orig_box: ob,
                            moved: false,
                            snap_x: None,
                            snap_y: None,
                            extras,
                        });
                    });
                }
            }
        }

        // Update hover cursor icon when idle over an overlay handle.
        if !primary_down && !gui_drag_active() {
            if let Some(p) = pointer {
                if let Some(handle) = self.gui_overlay_handle_at(viewport, p) {
                    ctx.set_cursor_icon(handle.cursor_icon());
                }
            }
        }

        let Some(st) = GUI_DRAG.with(|cell| cell.borrow().clone()) else {
            return false;
        };
        if !self.game.doc.selection.contains(&st.r) {
            self.finish_gui_2d_drag();
            return false;
        }
        if !primary_down {
            let dragged = st.moved;
            self.finish_gui_2d_drag();
            return dragged;
        }

        if let Some(cur_pos) = ctx.input(|i| i.pointer.interact_pos()).or(pointer) {
            let mut delta = cur_pos - st.start_pointer;
            let min_move = if st.handle == GuiHandle::Move { mech::DRAG_SELECT_MIN_PX } else { 1.0 };
            if st.moved || delta.length() >= min_move {
                const SNAP_THRESH_PX: f32 = 5.0;
                const MIN_DIM_PX: f32 = 4.0;
                let parent_sz = st.parent_rect.size();
                let snap_enabled = !ctx.input(|i| i.modifiers.alt);
                let shift_down = ctx.input(|i| i.modifiers.shift);
                let mut guide_x: Option<SnapGuide> = None;
                let mut guide_y: Option<SnapGuide> = None;

                match st.handle {
                    GuiHandle::Rotate => {
                        let c = st.orig_box.center;
                        let delta_deg = ((cur_pos - c).angle() - (st.start_pointer - c).angle()).to_degrees();
                        let mut next_rot = st.orig_rot + delta_deg;
                        if shift_down {
                            next_rot = (next_rot / 15.0).round() * 15.0;
                        }
                        self.game.doc.set_prop_live(st.r, ustr("Rotation"), Variant::Float32(next_rot));
                    }
                    GuiHandle::AnchorPoint => {
                        let w = st.orig_box.size.x.max(1.0);
                        let h = st.orig_box.size.y.max(1.0);
                        let local = st.orig_box.to_local_norm(cur_pos);
                        let mut ax = local.x.clamp(0.0, 1.0);
                        let mut ay = local.y.clamp(0.0, 1.0);
                        if snap_enabled {
                            for stop in [0.0f32, 0.5, 1.0] {
                                if ((ax - stop) * w).abs() <= SNAP_THRESH_PX {
                                    ax = stop;
                                }
                                if ((ay - stop) * h).abs() <= SNAP_THRESH_PX {
                                    ay = stop;
                                }
                            }
                        }
                        let shift_x = (ax - st.anchor.x) * w;
                        let shift_y = (ay - st.anchor.y) * h;
                        let compensated_pos = rbx_dom_weak::types::UDim2::new(
                            apply_udim_delta(st.orig_pos.x, shift_x, parent_sz.x, st.ui_scale),
                            apply_udim_delta(st.orig_pos.y, shift_y, parent_sz.y, st.ui_scale),
                        );
                        self.game.doc.set_prop_live(
                            st.r,
                            ustr("AnchorPoint"),
                            Variant::Vector2(rbx_dom_weak::types::Vector2::new(ax, ay)),
                        );
                        self.game.doc.set_prop_live(st.r, ustr("Position"), Variant::UDim2(compensated_pos));
                    }
                    GuiHandle::Move => {
                        if snap_enabled {
                            let base_aabb = st.orig_box.aabb();
                            let shifted = base_aabb.translate(delta);
                            let sibs = self.gui_sibling_rects(st.r, viewport);
                            let (cand_x, cand_y) = collect_gui_snap_candidates(st.parent_rect, &sibs);

                            let mut best_x = SNAP_THRESH_PX + 1.0;
                            let mut hit_x: Option<SnapCandidate> = None;
                            for edge in [shifted.center().x, shifted.left(), shifted.right()] {
                                for &(coord, is_parent, span) in &cand_x {
                                    let err = (coord - edge).abs();
                                    if err < best_x {
                                        best_x = err;
                                        hit_x = Some((coord, is_parent, span));
                                        delta.x = (shifted.min.x - base_aabb.min.x) + (coord - edge);
                                    }
                                }
                            }

                            let mut best_y = SNAP_THRESH_PX + 1.0;
                            let mut hit_y: Option<SnapCandidate> = None;
                            for edge in [shifted.center().y, shifted.top(), shifted.bottom()] {
                                for &(coord, is_parent, span) in &cand_y {
                                    let err = (coord - edge).abs();
                                    if err < best_y {
                                        best_y = err;
                                        hit_y = Some((coord, is_parent, span));
                                        delta.y = (shifted.min.y - base_aabb.min.y) + (coord - edge);
                                    }
                                }
                            }

                            let snapped = base_aabb.translate(delta);
                            if let Some((coord, is_parent, span)) = hit_x {
                                let ext = if is_parent { span } else { (snapped.top().min(span.0), snapped.bottom().max(span.1)) };
                                guide_x = Some(SnapGuide { coord, span: ext, is_parent });
                            }
                            if let Some((coord, is_parent, span)) = hit_y {
                                let ext = if is_parent { span } else { (snapped.left().min(span.0), snapped.right().max(span.1)) };
                                guide_y = Some(SnapGuide { coord, span: ext, is_parent });
                            }
                        }

                        let updated = rbx_dom_weak::types::UDim2::new(
                            apply_udim_delta(st.orig_pos.x, delta.x, parent_sz.x, st.ui_scale),
                            apply_udim_delta(st.orig_pos.y, delta.y, parent_sz.y, st.ui_scale),
                        );
                        self.game.doc.set_prop_live(st.r, ustr("Position"), Variant::UDim2(updated));
                        for item in &st.extras {
                            let item_pos = rbx_dom_weak::types::UDim2::new(
                                apply_udim_delta(item.orig_pos.x, delta.x, item.parent_rect.width(), item.ui_scale),
                                apply_udim_delta(item.orig_pos.y, delta.y, item.parent_rect.height(), item.ui_scale),
                            );
                            self.game.doc.set_prop_live(item.r, ustr("Position"), Variant::UDim2(item_pos));
                        }
                    }
                    resize_handle => {
                        let w0 = st.orig_box.size.x.max(1.0);
                        let h0 = st.orig_box.size.y.max(1.0);
                        let ux = st.orig_box.ux;
                        let uy = st.orig_box.uy;
                        let local_d = Vec2::new(delta.dot(ux), delta.dot(uy));
                        let (sx, sy) = resize_handle.resize_sides();
                        let mut lx0 = -w0 * 0.5;
                        let mut lx1 = w0 * 0.5;
                        let mut ly0 = -h0 * 0.5;
                        let mut ly1 = h0 * 0.5;

                        if sx < 0 {
                            lx0 = (lx0 + local_d.x).min(lx1 - MIN_DIM_PX);
                        } else if sx > 0 {
                            lx1 = (lx1 + local_d.x).max(lx0 + MIN_DIM_PX);
                        }
                        if sy < 0 {
                            ly0 = (ly0 + local_d.y).min(ly1 - MIN_DIM_PX);
                        } else if sy > 0 {
                            ly1 = (ly1 + local_d.y).max(ly0 + MIN_DIM_PX);
                        }

                        // Alignment snapping for axis-aligned resize operations.
                        if snap_enabled && st.orig_rot.abs() < 0.5 {
                            let cx = st.orig_box.center.x;
                            let cy = st.orig_box.center.y;
                            let (mut x0, mut x1) = (cx + lx0, cx + lx1);
                            let (mut y0, mut y1) = (cy + ly0, cy + ly1);
                            let sibs = self.gui_sibling_rects(st.r, viewport);
                            let (cand_x, cand_y) = collect_gui_snap_candidates(st.parent_rect, &sibs);

                            let mut hit_x: Option<SnapCandidate> = None;
                            if sx != 0 {
                                let moving = if sx < 0 { x0 } else { x1 };
                                let mut best = SNAP_THRESH_PX + 1.0;
                                for &(coord, is_parent, span) in &cand_x {
                                    let valid = if sx < 0 { coord <= x1 - MIN_DIM_PX } else { coord >= x0 + MIN_DIM_PX };
                                    let err = (coord - moving).abs();
                                    if valid && err < best {
                                        best = err;
                                        hit_x = Some((coord, is_parent, span));
                                    }
                                }
                                if let Some((coord, _, _)) = hit_x {
                                    if sx < 0 { x0 = coord; } else { x1 = coord; }
                                }
                            }

                            let mut hit_y: Option<SnapCandidate> = None;
                            if sy != 0 {
                                let moving = if sy < 0 { y0 } else { y1 };
                                let mut best = SNAP_THRESH_PX + 1.0;
                                for &(coord, is_parent, span) in &cand_y {
                                    let valid = if sy < 0 { coord <= y1 - MIN_DIM_PX } else { coord >= y0 + MIN_DIM_PX };
                                    let err = (coord - moving).abs();
                                    if valid && err < best {
                                        best = err;
                                        hit_y = Some((coord, is_parent, span));
                                    }
                                }
                                if let Some((coord, _, _)) = hit_y {
                                    if sy < 0 { y0 = coord; } else { y1 = coord; }
                                }
                            }

                            lx0 = x0 - cx;
                            lx1 = x1 - cx;
                            ly0 = y0 - cy;
                            ly1 = y1 - cy;
                            if let Some((coord, is_parent, span)) = hit_x {
                                let ext = if is_parent { span } else { (y0.min(span.0), y1.max(span.1)) };
                                guide_x = Some(SnapGuide { coord, span: ext, is_parent });
                            }
                            if let Some((coord, is_parent, span)) = hit_y {
                                let ext = if is_parent { span } else { (x0.min(span.0), x1.max(span.1)) };
                                guide_y = Some(SnapGuide { coord, span: ext, is_parent });
                            }
                        }

                        // Preserve aspect ratio when Shift is held on corner handles.
                        if shift_down && resize_handle.is_corner() && w0 > 1.0 && h0 > 1.0 {
                            let ratio = w0 / h0;
                            let rw = (lx1 - lx0).max(MIN_DIM_PX);
                            let rh = (rw / ratio).max(MIN_DIM_PX);
                            if sy < 0 {
                                ly0 = ly1 - rh;
                            } else if sy > 0 {
                                ly1 = ly0 + rh;
                            }
                        }

                        let dw = (lx1 - lx0) - w0;
                        let dh = (ly1 - ly0) - h0;
                        let mid_shift = ux * ((lx0 + lx1) * 0.5) + uy * ((ly0 + ly1) * 0.5);
                        let pos_delta = mid_shift - Vec2::new((0.5 - st.anchor.x) * dw, (0.5 - st.anchor.y) * dh);
                        let next_size = rbx_dom_weak::types::UDim2::new(
                            apply_udim_delta(st.orig_size.x, dw, parent_sz.x, st.ui_scale),
                            apply_udim_delta(st.orig_size.y, dh, parent_sz.y, st.ui_scale),
                        );
                        let next_pos = rbx_dom_weak::types::UDim2::new(
                            apply_udim_delta(st.orig_pos.x, pos_delta.x, parent_sz.x, st.ui_scale),
                            apply_udim_delta(st.orig_pos.y, pos_delta.y, parent_sz.y, st.ui_scale),
                        );
                        self.game.doc.set_prop_live(st.r, ustr("Size"), Variant::UDim2(next_size));
                        self.game.doc.set_prop_live(st.r, ustr("Position"), Variant::UDim2(next_pos));
                    }
                }

                GUI_DRAG.with(|cell| {
                    if let Some(cur) = cell.borrow_mut().as_mut() {
                        cur.moved = true;
                        cur.snap_x = guide_x;
                        cur.snap_y = guide_y;
                    }
                });
                ctx.request_repaint();
            }
        }
        true
    }

    /// Commits any in-progress 2D `GuiObject` drag into the undo history.
    pub(crate) fn finish_gui_2d_drag(&mut self) {
        let Some(st) = GUI_DRAG.with(|cell| cell.borrow_mut().take()) else {
            return;
        };
        let mut edits = Vec::new();
        let mut record_if_changed = |target: Ref, key_name: &str, before: Variant| {
            let key = ustr(key_name);
            if let Some(after) = self
                .game
                .doc
                .dom
                .get_by_ref(target)
                .and_then(|inst| inst.properties.get(&key))
                .cloned()
            {
                if after != before {
                    edits.push((target, key, Some(before), after));
                }
            }
        };

        record_if_changed(st.r, "Position", Variant::UDim2(st.orig_pos));
        record_if_changed(st.r, "Size", Variant::UDim2(st.orig_size));
        record_if_changed(st.r, "Rotation", Variant::Float32(st.orig_rot));
        record_if_changed(
            st.r,
            "AnchorPoint",
            Variant::Vector2(rbx_dom_weak::types::Vector2::new(st.anchor.x, st.anchor.y)),
        );
        for extra in &st.extras {
            record_if_changed(extra.r, "Position", Variant::UDim2(extra.orig_pos));
        }

        if !edits.is_empty() {
            let action_name = match st.handle {
                GuiHandle::Move if !st.extras.is_empty() => "Move GuiObjects",
                GuiHandle::Move => "Move GuiObject",
                GuiHandle::Rotate => "Rotate GuiObject",
                GuiHandle::AnchorPoint => "Move AnchorPoint",
                _ => "Resize GuiObject",
            };
            self.game.doc.record_props(action_name, edits);
        }
    }

    /// Renders 2D selection outlines, resize handles, rotation lollipop, AnchorPoint crosshair,
    /// snap alignment guides, and live drag telemetry pill for selected `GuiObject`s.
    fn draw_gui_selection_overlay(&self, painter: &egui::Painter, viewport: Rect) {
        let pal = crate::studio_ui::theme::current();
        let accent = pal.accent;
        let stroke_quad = |quad: [Pos2; 4], stroke: Stroke| {
            for i in 0..4 {
                painter.line_segment([quad[i], quad[(i + 1) % 4]], stroke);
            }
        };

        let selected = self.selected_gui_objects_oriented(viewport);
        if selected.is_empty() {
            if let Some((_, host_ob)) = self.selected_gui_modifier_host_box(viewport) {
                let tint = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 165);
                stroke_quad(host_ob.quad, Stroke::new(1.5, tint));
            }
            return;
        }

        let active_drag = GUI_DRAG.with(|cell| cell.borrow().clone());
        if let Some(st) = active_drag.as_ref().filter(|s| s.moved) {
            if let Some(gx) = st.snap_x {
                let col = if gx.is_parent { pal.danger } else { pal.info };
                painter.line_segment([Pos2::new(gx.coord, gx.span.0), Pos2::new(gx.coord, gx.span.1)], Stroke::new(1.0, col));
            }
            if let Some(gy) = st.snap_y {
                let col = if gy.is_parent { pal.danger } else { pal.info };
                painter.line_segment([Pos2::new(gy.span.0, gy.coord), Pos2::new(gy.span.1, gy.coord)], Stroke::new(1.0, col));
            }
        }

        let (primary_r, primary_ob, anchor_bb) = if selected.len() > 1 {
            let soft = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 160);
            let mut union_rect = Rect::NOTHING;
            for (_, ob) in &selected {
                stroke_quad(ob.quad, Stroke::new(1.25, soft));
                union_rect = union_rect.union(ob.aabb());
            }
            painter.rect_stroke(union_rect, 0.0, Stroke::new(1.75, accent), egui::StrokeKind::Outside);
            let drag_ref = active_drag.as_ref().map(|s| s.r);
            let (pr, pob) = drag_ref
                .and_then(|ar| selected.iter().copied().find(|(sr, _)| *sr == ar))
                .unwrap_or(selected[0]);
            (pr, pob, union_rect)
        } else {
            let (r, ob) = selected[0];
            let bb = ob.aabb();
            stroke_quad(ob.quad, Stroke::new(2.0, accent));

            let (pos_locked, size_locked) = self.gui_layout_locks(r);
            let precise = gui_precise_pointer();
            let half_sz = if precise { 4.0 } else { 6.0 };
            if !size_locked {
                let hx = ob.ux * half_sz;
                let hy = ob.uy * half_sz;
                for (_, c) in ob.handle_centers() {
                    let corners = vec![c - hx - hy, c + hx - hy, c + hx + hy, c - hx + hy];
                    painter.add(egui::Shape::convex_polygon(corners, pal.panel, Stroke::new(1.5, accent)));
                }
            }

            let (knob_pos, stem_base) = ob.rotate_lollipop(viewport);
            painter.line_segment([stem_base, knob_pos], Stroke::new(1.5, accent));
            let knob_r = if precise { 4.5 } else { 6.0 };
            painter.circle_filled(knob_pos, knob_r, pal.panel);
            painter.circle_stroke(knob_pos, knob_r, Stroke::new(1.5, accent));

            if pos_locked {
                let galley = painter.layout_no_wrap("Layout".into(), egui::FontId::proportional(10.0), pal.text_on_accent);
                let badge = Rect::from_min_size(
                    Pos2::new(bb.left(), (bb.top() - 18.0).max(viewport.top() + 2.0)),
                    galley.size() + Vec2::new(8.0, 2.0),
                );
                painter.rect_filled(badge, 3.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 220));
                painter.galley(badge.min + Vec2::new(4.0, 1.0), galley, pal.text_on_accent);
            }

            let anchor = match self.game.doc.prop(r, "AnchorPoint") {
                Some(Variant::Vector2(v)) => Vec2::new(v.x, v.y),
                _ => Vec2::ZERO,
            };
            let ap = ob.local_point(anchor);
            let arm = 5.5;
            painter.line_segment([ap - ob.ux * arm, ap + ob.ux * arm], Stroke::new(1.5, accent));
            painter.line_segment([ap - ob.uy * arm, ap + ob.uy * arm], Stroke::new(1.5, accent));
            painter.circle_filled(ap, 2.5, pal.panel);
            painter.circle_stroke(ap, 2.5, Stroke::new(1.5, accent));
            (r, ob, bb)
        };

        // Live drag value badge above the selection box.
        let Some(st) = active_drag.as_ref().filter(|s| s.r == primary_r && s.moved) else {
            return;
        };
        let readout = match st.handle {
            GuiHandle::Move => {
                let pos = match self.game.doc.prop(primary_r, "Position") {
                    Some(Variant::UDim2(u)) => u,
                    _ => st.orig_pos,
                };
                if st.extras.is_empty() {
                    format!("Pos: {}", fmt_udim2(pos))
                } else {
                    format!("Pos: {}  ({} items)", fmt_udim2(pos), st.extras.len() + 1)
                }
            }
            GuiHandle::Rotate => {
                let rot = match self.game.doc.prop(primary_r, "Rotation") {
                    Some(Variant::Float32(f)) => f,
                    Some(Variant::Float64(f)) => f as f32,
                    _ => st.orig_rot,
                };
                format!("Rot: {rot:.1}°")
            }
            GuiHandle::AnchorPoint => {
                let ap = match self.game.doc.prop(primary_r, "AnchorPoint") {
                    Some(Variant::Vector2(v)) => Vec2::new(v.x, v.y),
                    _ => st.anchor,
                };
                format!("Anchor: ({:.2}, {:.2})", ap.x, ap.y)
            }
            _ => {
                let sz = match self.game.doc.prop(primary_r, "Size") {
                    Some(Variant::UDim2(u)) => u,
                    _ => st.orig_size,
                };
                format!(
                    "Size: {}  ({}×{} px)",
                    fmt_udim2(sz),
                    primary_ob.size.x.round() as i32,
                    primary_ob.size.y.round() as i32
                )
            }
        };
        let galley = painter.layout_no_wrap(readout, egui::FontId::monospace(11.0), pal.text);
        let pill_sz = galley.size() + Vec2::new(10.0, 4.0);
        let pill_min = Pos2::new(
            (anchor_bb.center().x - pill_sz.x * 0.5)
                .clamp(viewport.left() + 4.0, (viewport.right() - pill_sz.x - 4.0).max(viewport.left() + 4.0)),
            (anchor_bb.top() - pill_sz.y - 6.0).max(viewport.top() + 4.0),
        );
        let pill = Rect::from_min_size(pill_min, pill_sz);
        painter.rect_filled(pill, 4.0, Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 232));
        painter.rect_stroke(pill, 4.0, Stroke::new(1.0, accent), egui::StrokeKind::Inside);
        painter.galley(pill.min + Vec2::new(5.0, 2.0), galley, pal.text);
    }

    /// Floating quick-action toolbar positioned near selected 2D StarterGui objects.
    fn draw_gui_quick_actions_bar(&mut self, ui: &mut egui::Ui, viewport: Rect) {
        if self.game.is_playing() || !self.ui.show_gui || gui_drag_active() {
            return;
        }
        let selected = self.selected_gui_objects_oriented(viewport);
        if selected.is_empty() {
            return;
        }
        let bounds = selected.iter().fold(Rect::NOTHING, |acc, (_, ob)| acc.union(ob.aabb()));
        let precise = gui_precise_pointer();
        let handle_half = if precise { 4.0 } else { 6.0 };
        let stem_len = if precise { 20.0 } else { 26.0 };
        let knob_below = selected.len() == 1 && selected[0].1.rotate_lollipop(viewport).0.y > bounds.bottom();
        let gap_below = if knob_below { stem_len + 12.0 } else { handle_half + 8.0 };
        let gap_above = if knob_below { handle_half + 8.0 } else { stem_len + 12.0 };
        let bar_w = 248.0f32.min((viewport.width() - 12.0).max(120.0));
        let bar_h = 30.0f32;
        let x = (bounds.center().x - bar_w * 0.5)
            .clamp(viewport.left() + 6.0, (viewport.right() - bar_w - 6.0).max(viewport.left() + 6.0));
        let y = if bounds.bottom() + gap_below + bar_h <= viewport.bottom() - 4.0 {
            bounds.bottom() + gap_below
        } else if bounds.top() - gap_above - bar_h >= viewport.top() + 4.0 {
            bounds.top() - gap_above - bar_h
        } else {
            (viewport.bottom() - bar_h - 10.0).max(viewport.top() + 6.0)
        };

        let pal = crate::studio_ui::theme::current();
        let area = egui::Area::new(egui::Id::new("gui_quick_actions_bar"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(x, y))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(pal.panel.r(), pal.panel.g(), pal.panel.b(), 238))
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(egui::CornerRadius::same(7))
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let btn = |ui: &mut egui::Ui, icon: &str, tip: &str| -> bool {
                                let (r, resp) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::click());
                                if resp.hovered() {
                                    ui.painter().rect_filled(r, 5.0, pal.hover);
                                }
                                rostudio_engine::ti::paint(
                                    ui.painter(),
                                    Rect::from_center_size(r.center(), egui::Vec2::splat(16.0)),
                                    icon,
                                    pal.text,
                                );
                                resp.on_hover_text(tip).clicked()
                            };
                            if btn(ui, "percentage", "Convert Position & Size to Scale") {
                                self.convert_gui_scale_offset(true);
                            }
                            if btn(ui, "ruler", "Convert Position & Size to Offset (px)") {
                                self.convert_gui_scale_offset(false);
                            }
                            if btn(ui, "stack-backward", "Send Backward (ZIndex -1)") {
                                self.bump_gui_zindex(-1);
                            }
                            if btn(ui, "stack-forward", "Bring Forward (ZIndex +1)") {
                                self.bump_gui_zindex(1);
                            }
                            if btn(ui, "align-box-center-middle", "Center in Parent") {
                                self.center_gui_in_parent();
                            }
                            if btn(ui, "arrows-maximize", "Fill Parent") {
                                self.fill_gui_parent();
                            }
                            if btn(ui, "copy", "Duplicate") {
                                self.duplicate();
                            }
                            if btn(ui, "trash", "Delete") {
                                self.delete();
                            }
                        });
                    });
            });
        self.mobile_window_rects.push(area.response.rect);
    }
}

#[cfg(test)]
mod gui_2d_drag_tests {
    use super::*;

    fn make_unrotated_box(center: Pos2, size: Vec2) -> OrientedBox {
        let half = size * 0.5;
        let quad = [
            Pos2::new(center.x - half.x, center.y - half.y),
            Pos2::new(center.x + half.x, center.y - half.y),
            Pos2::new(center.x + half.x, center.y + half.y),
            Pos2::new(center.x - half.x, center.y + half.y),
        ];
        OrientedBox::from_parts(center, size, 0.0, quad)
    }

    #[test]
    fn oriented_box_touch_hit_zones_and_bar_clearance() {
        let vp = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        for dim in [36.0f32, 64.0f32] {
            let ob = make_unrotated_box(Pos2::new(320.0, 210.0), Vec2::splat(dim));
            assert_eq!(
                gui_overlay_handle_at_box(ob, vp, ob.center, false, false, Vec2::ZERO, false),
                Some(GuiHandle::Move)
            );
            assert_eq!(
                gui_overlay_handle_at_box(ob, vp, ob.center + Vec2::new(2.0, -2.0), false, false, Vec2::splat(0.5), false),
                Some(GuiHandle::Move)
            );
            for (handle, pt) in ob.handle_centers() {
                assert_eq!(
                    gui_overlay_handle_at_box(ob, vp, pt, false, false, Vec2::ZERO, false),
                    Some(handle)
                );
            }
            let (knob, _) = ob.rotate_lollipop(vp);
            assert_eq!(
                gui_overlay_handle_at_box(ob, vp, knob, false, false, Vec2::ZERO, false),
                Some(GuiHandle::Rotate)
            );
            let drag_zone = gui_direct_drag_rect(ob, vp, false);
            assert!(drag_zone.contains(knob));
            assert!(ob.handle_centers().iter().all(|(_, pt)| drag_zone.contains(*pt)));
            assert!(drag_zone.max.y < ob.aabb().max.y + 14.0);
        }
    }

    #[test]
    fn gui_drag_init_blocks_reentry_while_active() {
        GUI_DRAG.with(|cell| *cell.borrow_mut() = None);
        assert!(should_init_gui_drag(true, false));
        let ob = make_unrotated_box(Pos2::new(200.0, 180.0), Vec2::splat(50.0));
        let start = Pos2::new(200.0, 180.0);
        GUI_DRAG.with(|cell| {
            *cell.borrow_mut() = Some(GuiDragState {
                r: Ref::none(),
                handle: GuiHandle::Move,
                start_pointer: start,
                orig_pos: rbx_dom_weak::types::UDim2::new(
                    rbx_dom_weak::types::UDim::new(0.0, 175),
                    rbx_dom_weak::types::UDim::new(0.0, 155),
                ),
                orig_size: rbx_dom_weak::types::UDim2::new(
                    rbx_dom_weak::types::UDim::new(0.0, 50),
                    rbx_dom_weak::types::UDim::new(0.0, 50),
                ),
                orig_rot: 0.0,
                parent_rect: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0)),
                ui_scale: 1.0,
                anchor: Vec2::ZERO,
                orig_box: ob,
                moved: false,
                snap_x: None,
                snap_y: None,
                extras: Vec::new(),
            });
        });
        assert!(!should_init_gui_drag(false, true));
        assert!(!should_init_gui_drag(true, true));
        GUI_DRAG.with(|cell| {
            let st = cell.borrow();
            let active = st.as_ref().expect("active drag state preserved");
            assert_eq!(active.start_pointer, start);
            assert_eq!(active.handle, GuiHandle::Move);
        });
        GUI_DRAG.with(|cell| *cell.borrow_mut() = None);
    }

    #[test]
    fn apply_udim_delta_preserves_scale_and_offset_modes() {
        let scale_only = rbx_dom_weak::types::UDim::new(0.25, 0);
        let scaled = apply_udim_delta(scale_only, 100.0, 400.0, 1.0);
        assert!((scaled.scale - 0.5).abs() < 1e-5);
        assert_eq!(scaled.offset, 0);

        let offset_only = rbx_dom_weak::types::UDim::new(0.0, 40);
        let shifted = apply_udim_delta(offset_only, 30.0, 400.0, 2.0);
        assert_eq!(shifted.scale, 0.0);
        assert_eq!(shifted.offset, 55);
    }

    #[test]
    fn rotate_tool_does_not_push_giant_direct_drag_box_blocking_camera_orbit() {
        // Regression test: previously viewport.rs pushed a 248x248 direct_drag rect
        // around the Rotate/Transform gizmo center, which caused Touch::on_view() to
        // reject 1-finger camera look and 2-finger pinch/pan across most of a mobile
        // viewport while posing rigs in RuANIMATOR.
        let src = include_str!("viewport.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !prod.contains("Vec2::splat((mech::GIZMO_RING_PX * 1.25 + 24.0) * 2.0)"),
            "Rotate/Transform gizmo must not push a giant 248x248 direct_drag rect over the viewport"
        );
        assert!(
            prod.contains(".core_direct_drag_rects(visible)")
                && prod.contains("<= vp_area * 0.75"),
            "CoreGui direct_drag rects must filter out fullscreen (>75% viewport) overlays"
        );
    }

    #[test]
    fn newly_inserted_part_in_same_frame_is_picked_instead_of_part_behind() {
        use rbx_dom_weak::InstanceBuilder;
        use rostudio_core::doc;
        let mut app = crate::app::RoStudioApp::new_in(
            &egui::Context::default(),
            None,
            None,
            None,
            crate::app::Harness::interactive(),
            false,
        );
        let ed = &mut app.ed;
        ed.game.doc = doc::Document::empty();
        let root = ed.game.doc.dom.root_ref();
        let ws = ed.game.doc.insert(root, InstanceBuilder::new("Workspace").with_name("Workspace"));
        // Background unlocked part at z = -20
        let bg = ed.game.doc.insert(
            ws,
            doc::new_part("BackWall", 1, Vec3::new(0.0, 0.0, -20.0), Vec3::new(20.0, 20.0, 2.0), [120, 120, 120]),
        );
        // Position camera looking straight down -Z toward the parts.
        ed.game.cam.pos = Vec3::new(0.0, 0.0, 10.0);
        ed.game.cam.yaw = 0.0;
        ed.game.cam.pitch = 0.0;
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        ed.game.viewport_rect = rect;
        ed.game.frame_no = 42;
        ed.game.sync_scene_if_needed();
        assert_eq!(ed.pick(rect, rect.center(), true), Some(bg));

        // Same frame: user places a new part in front of BackWall at z = -5.
        let front = ed.game.doc.insert(
            ws,
            doc::new_part("NewPart", 1, Vec3::new(0.0, 0.0, -5.0), Vec3::new(4.0, 4.0, 4.0), [163, 162, 165]),
        );
        // Even though frame_no is unchanged (42), doc.revision advanced so
        // sync_scene_if_needed() must sync the new part into scene.parts.
        assert!(ed.game.sync_scene_if_needed(), "same-frame part insert must trigger scene sync");
        assert_eq!(ed.pick(rect, rect.center(), true), Some(front));
        assert_eq!(ed.hover_pick(rect, rect.center(), true), Some(front));
    }
}
