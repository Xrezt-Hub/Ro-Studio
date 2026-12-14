//! Editor camera: fly (WASD + right-drag look) and orbit (around a focus point).

use egui::{Pos2, Rect};
use glam::{DMat4, Mat3, Mat4, Vec3, Vec4};

use rostudio_core::math::Ray;
use rostudio_core::mech;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    Fly,
    Orbit,
}

/// Camera-relative floating-origin helper for high-precision 3D rendering far
/// from the world origin `(0, 0, 0)`.
///
/// Within [`Self::THRESHOLD`] studs of the world origin, `origin` is
/// [`Vec3::ZERO`] so near-origin scenes incur zero overhead and remain
/// bit-for-bit identical to world-space rendering. Beyond that threshold,
/// subtracting `origin` in `f64` ([`glam::DVec3`]) before narrowing to `f32` cancels
/// large translation magnitudes and prevents vertex jitter and depth/Z-fighting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FarOrigin {
    origin: Vec3,
}

impl Default for FarOrigin {
    fn default() -> Self {
        Self::ZERO
    }
}

impl FarOrigin {
    /// Identity origin (no shift).
    pub const ZERO: Self = Self { origin: Vec3::ZERO };

    /// Distance from `(0, 0, 0)` (in studs) above which floating-origin
    /// shifting activates.
    pub const THRESHOLD: f32 = 4096.0;

    /// Squared activation threshold (`THRESHOLD * THRESHOLD`).
    pub const THRESHOLD_SQ: f32 = Self::THRESHOLD * Self::THRESHOLD;

    /// Grid snap cell size (in studs) for renderer-side floating origin so
    /// static instance buffers only re-upload when the camera crosses a cell
    /// boundary while keeping GPU coordinates within ~886 studs of the local
    /// origin (sub-millimeter `f32` precision).
    pub const SNAP_CELL: f32 = 1024.0;

    /// Computes an exact camera-relative origin from `cam_pos`.
    ///
    /// Returns [`Self::ZERO`] when `cam_pos` is within [`Self::THRESHOLD`]
    /// studs of the world origin (or non-finite).
    #[inline]
    pub fn from_camera_pos(cam_pos: Vec3) -> Self {
        if !cam_pos.is_finite() || cam_pos.length_squared() <= Self::THRESHOLD_SQ {
            Self::ZERO
        } else {
            Self { origin: cam_pos }
        }
    }

    /// Computes a grid-snapped floating origin from `cam_pos` using `cell_size`
    /// studs per cell.
    ///
    /// Returns [`Self::ZERO`] when `cam_pos` is within [`Self::THRESHOLD`]
    /// studs of the world origin (or non-finite).
    #[inline]
    pub fn snapped(cam_pos: Vec3, cell_size: f32) -> Self {
        if !cam_pos.is_finite() || cam_pos.length_squared() <= Self::THRESHOLD_SQ {
            return Self::ZERO;
        }
        let step = if cell_size.is_finite() && cell_size > 0.0 {
            f64::from(cell_size)
        } else {
            return Self { origin: cam_pos };
        };
        let snapped = (cam_pos.as_dvec3() / step).round() * step;
        Self { origin: snapped.as_vec3() }
    }

    /// Returns the world-space origin offset (`Vec3::ZERO` when inactive).
    #[inline]
    pub const fn origin(self) -> Vec3 {
        self.origin
    }

    /// Returns `true` when floating-origin shifting is active.
    #[inline]
    pub fn is_active(self) -> bool {
        self.origin != Vec3::ZERO
    }

    /// Shifts a world-space position into this origin's local space using
    /// `f64` subtraction before narrowing to `f32`.
    #[inline]
    pub fn shift_pos(self, world_pos: Vec3) -> Vec3 {
        shifted_pos(world_pos, self.origin)
    }

    /// Shifts a world-space view-projection (or shadow-projection) matrix into
    /// this origin's local space by post-multiplying `T(+origin)` in `f64` so
    /// high-magnitude translation terms cancel cleanly.
    #[inline]
    pub fn shift_view_proj(self, view_proj: Mat4) -> Mat4 {
        if !self.is_active() {
            return view_proj;
        }
        (view_proj.as_dmat4() * DMat4::from_translation(self.origin.as_dvec3())).as_mat4()
    }
}

/// Shifts `world_pos` relative to `origin` using [`glam::DVec3`] subtraction before
/// casting back to [`Vec3`], so high-magnitude coordinates cancel without
/// catastrophic `f32` precision loss.
#[inline]
pub fn shifted_pos(world_pos: Vec3, origin: Vec3) -> Vec3 {
    if origin == Vec3::ZERO {
        return world_pos;
    }
    (world_pos.as_dvec3() - origin.as_dvec3()).as_vec3()
}

/// Studio Settings > Camera, as the editor passes them in (the settings
/// store lives above the renderer). Defaults are Studio's (mech::CAMERA_*).
#[derive(Debug, Clone, Copy)]
pub struct CameraPrefs {
    /// Camera Speed: fly studs/s (mech::FLY_SPEED at 1.5).
    pub fly_speed: f32,
    /// Camera Shift Speed: the wheel's studs per notch with Shift, and the
    /// fly speed factor with Shift.
    pub shift_speed: f32,
    /// Camera Mouse Wheel Speed: studs per wheel notch.
    pub scroll_speed: f32,
    /// Camera Zoom to Mouse Position.
    pub zoom_to_mouse: bool,
    /// Camera Pan Speed (a factor, default 1).
    pub pan_speed: f32,
    /// Viewport mouse look sensitivity multiplier (default 1).
    pub look_sensitivity: f32,
    /// Invert vertical mouse look in the editor viewport (default false).
    pub invert_y: bool,
}

impl Default for CameraPrefs {
    fn default() -> Self {
        CameraPrefs {
            fly_speed: mech::FLY_SPEED,
            shift_speed: mech::FLY_SHIFT_FACTOR,
            scroll_speed: mech::WHEEL_STEP,
            zoom_to_mouse: mech::WHEEL_ZOOM_TO_MOUSE,
            pan_speed: 1.0,
            look_sensitivity: 1.0,
            invert_y: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Camera {
    pub pos: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_deg: f32,
    /// The point orbit mode circles and zoom aims at.
    pub focus: Vec3,
    pub mode: CameraMode,
    /// A game's Camera.CFrame rotation (Play), roll included; used only
    /// while it still looks where yaw / pitch do, so anything that turns
    /// the camera by yaw / pitch drops it. Without it a view straight
    /// down came out turned 180° (pitch −π/2 has cos < 0 in f32).
    pub basis: Option<Mat3>,
    /// A game Camera's orthographic projection (ProjectionType Orthographic):
    /// OrthographicSize and OrthographicMode (0 Vertical, 1 Horizontal,
    /// 2 Diagonal, 3 MaxAxis), and ViewStretch (Studio with
    /// SupportOrthoCameraApi on: checks/parity/world.md).
    pub ortho: Option<(f32, u32)>,
    pub stretch: f32,
    pub view_transition: Option<(glam::Quat, glam::Quat, f32, f32)>,
    pub ndc_offset: glam::Vec2,
    pub target_ndc_offset: glam::Vec2,
    pub focus_transition: Option<(Vec3, Vec3, Vec3, Vec3, f32)>,
    /// When true, camera orbits and zooms around `focus` while translation
    /// (WASD/QE, pan, move joystick) is blocked.
    pub locked: bool,
}

impl Default for Camera {
    fn default() -> Self {
        let pos = Vec3::from(mech::START_CAMERA_POS);
        let pitch = mech::START_CAMERA_PITCH_DEG.to_radians();
        let mut c = Camera {
            pos,
            yaw: 0.0,
            pitch,
            fov_deg: mech::FOV_DEG,
            focus: Vec3::ZERO,
            mode: CameraMode::Fly,
            basis: None,
            ortho: None,
            stretch: 1.0,
            view_transition: None,
            ndc_offset: glam::Vec2::ZERO,
            target_ndc_offset: glam::Vec2::ZERO,
            focus_transition: None,
            locked: false,
        };
        c.focus = c.pos + c.forward() * pos.length();
        c
    }
}

impl Camera {
    /// Snap around the current focus without changing the orbit distance or lens.
    pub fn select_view(&mut self, direction: Vec3) {
        self.view_transition = None;
        let distance = self.pos.distance(self.focus).max(0.1);
        let back = direction.normalize();
        let up = if back.y.abs() > 0.99 { -Vec3::Z } else { Vec3::Y };
        let right = up.cross(back).normalize();
        self.pos = self.focus + back * distance;
        self.set_rotation(Mat3::from_cols(right, back.cross(right), back));
    }

    pub fn animate_view(&mut self, direction: Vec3) {
        let start = glam::Quat::from_mat3(&Mat3::from_cols(self.right(), self.up(), -self.forward()));
        let mut target = self.clone();
        target.select_view(direction);
        let end = glam::Quat::from_mat3(&target.basis.unwrap());
        self.view_transition = Some((start, end, 0.0, self.pos.distance(self.focus)));
    }

    #[inline]
    fn framing_distance(&self, radius: f32) -> f32 {
        let clamped_r = if radius.is_finite() { radius.max(1.0) } else { 1.0 };
        let half_fov_tan = (self.fov_deg.to_radians() * 0.5).tan();
        (clamped_r * mech::FOCUS_DISTANCE_FACTOR) / half_fov_tan
    }

    #[inline]
    fn cubic_ease(u: f32) -> f32 {
        u * u * (3.0 - 2.0 * u)
    }

    /// Starts a smooth eased transition to frame a sphere at `center` with
    /// `radius`, leaving the current camera orientation intact.
    pub fn animate_focus(&mut self, center: Vec3, radius: f32) {
        if self.locked || !center.is_finite() {
            return;
        }
        let goal_pos = center - self.forward() * self.framing_distance(radius);
        self.focus_transition = Some((self.pos, goal_pos, self.focus, center, 0.0));
    }

    /// Updates the locked orbit pivot to `center`, preserving current viewing
    /// direction / orbit orientation and clamped distance.
    pub fn set_lock_target_pos(&mut self, center: Vec3) {
        if !center.is_finite() {
            return;
        }
        self.focus_transition = None;
        let raw_dist = (self.pos - self.focus).length();
        let dist = if raw_dist.is_finite() {
            raw_dist.clamp(0.5, 5000.0)
        } else {
            10.0
        };
        self.focus = center;
        self.pos = center - self.forward() * dist;
    }

    /// Steps all active camera animations (orientation, focus framing, and NDC
    /// viewport shift) forward by `dt` seconds.
    pub fn tick(&mut self, dt: f32) -> bool {
        self.advance_view(dt)
    }

    fn step_view_rotation(&mut self, dt: f32) -> bool {
        let Some((from_q, to_q, progress, dist)) = self.view_transition else {
            return false;
        };
        let next = (progress + dt / 0.2).min(1.0);
        let rot = Mat3::from_quat(from_q.slerp(to_q, Self::cubic_ease(next)));
        self.set_rotation(rot);
        self.pos = self.focus + rot.z_axis * dist;
        self.view_transition = (next < 1.0).then_some((from_q, to_q, next, dist));
        true
    }

    fn step_focus_lerp(&mut self, dt: f32) -> bool {
        if self.locked {
            self.focus_transition = None;
            return false;
        }
        let Some((p0, p1, f0, f1, progress)) = self.focus_transition else {
            return false;
        };
        const FOCUS_DURATION_SECS: f32 = 0.24;
        let next = (progress + dt / FOCUS_DURATION_SECS).min(1.0);
        let weight = Self::cubic_ease(next);
        self.pos = p0.lerp(p1, weight);
        self.focus = f0.lerp(f1, weight);
        self.focus_transition = (next < 1.0).then_some((p0, p1, f0, f1, next));
        true
    }

    fn step_ndc_shift(&mut self, dt: f32) -> bool {
        const SNAP_EPS_SQ: f32 = 1e-6;
        const DAMPING_RATE: f32 = 14.0;
        let remaining = self.target_ndc_offset - self.ndc_offset;
        if remaining.length_squared() <= SNAP_EPS_SQ {
            return false;
        }
        let blend = (1.0 - (-dt.max(0.0) * DAMPING_RATE).exp()).clamp(0.0, 1.0);
        let candidate = self.ndc_offset.lerp(self.target_ndc_offset, blend);
        self.ndc_offset = if (self.target_ndc_offset - candidate).length_squared() <= SNAP_EPS_SQ {
            self.target_ndc_offset
        } else {
            candidate
        };
        true
    }

    pub fn advance_view(&mut self, dt: f32) -> bool {
        let rotated = self.step_view_rotation(dt);
        let focused = self.step_focus_lerp(dt);
        let shifted = self.step_ndc_shift(dt);
        rotated || focused || shifted
    }

    fn forward_yp(&self) -> Vec3 {
        Vec3::new(
            -self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            -self.yaw.cos() * self.pitch.cos(),
        )
    }

    /// The game camera's rotation while it still agrees with yaw / pitch.
    fn game_basis(&self) -> Option<Mat3> {
        self.basis
            .filter(|b| (-b.z_axis - self.forward_yp()).length() < 1e-3)
    }

    /// Sets the view from a rotation (Camera.CFrame in Play), keeping yaw /
    /// pitch in step for everything that reads them.
    pub fn set_rotation(&mut self, rot: Mat3) {
        let look = -rot.z_axis;
        self.pitch = look.y.clamp(-1.0, 1.0).asin();
        self.yaw = (-look.x).atan2(-look.z);
        self.basis = Some(rot);
    }

    pub fn forward(&self) -> Vec3 {
        match self.game_basis() {
            Some(b) => -b.z_axis,
            None => self.forward_yp(),
        }
    }

    pub fn right(&self) -> Vec3 {
        match self.game_basis() {
            Some(b) => b.x_axis,
            None => self.forward().cross(Vec3::Y).normalize_or(Vec3::X),
        }
    }

    pub fn up(&self) -> Vec3 {
        self.right().cross(self.forward())
    }

    pub fn view(&self) -> Mat4 {
        self.view_at(self.pos)
    }

    fn view_at(&self, pos: Vec3) -> Mat4 {
        match self.game_basis() {
            Some(b) => Mat4::look_to_rh(pos, -b.z_axis, b.y_axis),
            None => Mat4::look_to_rh(pos, self.forward(), Vec3::Y),
        }
    }

    /// The inverse of `view_proj` with the camera at the origin, inverted in
    /// f64: what the shader rebuilds view directions from (the sky, ray_dir).
    /// The camera's translation inside an f32 inverse costs the sky its
    /// direction far from the origin: 0.3° of wobble at 1000 studs, 6° at
    /// 20000, so the skybox jittered as the camera moved.
    pub fn inv_view_proj_rel(&self, rect: Rect) -> Mat4 {
        let proj = self.proj(rect.width() / rect.height().max(1.0));
        (proj.as_dmat4() * self.view_at(Vec3::ZERO).as_dmat4())
            .inverse()
            .as_mat4()
    }

    /// Half the orthographic view's width and height (studs): Studio sizes
    /// the height (Vertical), width (Horizontal), diagonal or larger side
    /// (MaxAxis) by OrthographicSize; ViewStretch widens it.
    fn ortho_half(&self, aspect: f32) -> Option<(f32, f32)> {
        let (size, mode) = self.ortho?;
        let a = aspect.max(0.01);
        let s = size * 0.5;
        let h = match mode {
            1 => s / a,
            2 => s / (1.0 + a * a).sqrt(),
            3 if a >= 1.0 => s / a,
            _ => s,
        };
        Some((h * a * self.stretch.max(1e-3), h))
    }

    /// Applies a post-projection XY translation in NDC space by pre-multiplying
    /// `proj` with a clip-space offset matrix, leaving Z/W depth untouched.
    fn with_ndc_shift(&self, proj: Mat4) -> Mat4 {
        if self.ndc_offset == glam::Vec2::ZERO {
            return proj;
        }
        Mat4::from_translation(self.ndc_offset.extend(0.0)) * proj
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        let base = if let Some((w, h)) = self.ortho_half(aspect) {
            // The near plane is the camera's own (nothing behind it draws).
            Mat4::orthographic_rh(-w, w, -h, h, 0.0, mech::FAR)
        } else {
            Mat4::perspective_rh(
                self.fov_deg.to_radians(),
                aspect.max(0.01),
                mech::NEAR,
                mech::FAR,
            )
        };
        self.with_ndc_shift(base)
    }

    pub fn view_proj(&self, rect: Rect) -> Mat4 {
        self.proj(rect.width() / rect.height().max(1.0)) * self.view()
    }

    /// What the GPU draws with: reverse-Z (near = 1, infinitely far = 0),
    /// which keeps depth precise far away and stops distant flicker.
    pub fn view_proj_reverse_z(&self, rect: Rect) -> Mat4 {
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
        let base = if let Some((w, h)) = self.ortho_half(aspect) {
            // Reverse-Z: the camera plane at 1, FAR at 0.
            Mat4::orthographic_rh(-w, w, -h, h, mech::FAR, 0.0)
        } else {
            Mat4::perspective_infinite_reverse_rh(self.fov_deg.to_radians(), aspect, mech::NEAR)
        };
        self.with_ndc_shift(base) * self.view()
    }

    /// Camera-relative view-projection matrix and the active origin shift.
    ///
    /// Within [`FarOrigin::THRESHOLD`] studs of `(0, 0, 0)`, returns
    /// `(self.proj(aspect) * self.view(), Vec3::ZERO)` identically to the
    /// standard world-space path. Beyond that threshold, shifts the camera to
    /// the local origin and builds `proj * view_at(cam - origin)` in `f64`
    /// before narrowing to `f32`.
    pub fn camera_relative_view_proj(&self, aspect: f32) -> (Mat4, Vec3) {
        let fo = FarOrigin::from_camera_pos(self.pos);
        if !fo.is_active() {
            return (self.proj(aspect) * self.view(), Vec3::ZERO);
        }
        let rel_pos = fo.shift_pos(self.pos);
        let vp = (self.proj(aspect).as_dmat4() * self.view_at(rel_pos).as_dmat4()).as_mat4();
        (vp, fo.origin())
    }

    /// Reverse-Z variant of [`Self::camera_relative_view_proj`] for GPU
    /// rendering (`near = 1`, `far = 0`).
    pub fn camera_relative_view_proj_reverse_z(&self, rect: Rect) -> (Mat4, Vec3) {
        let fo = FarOrigin::from_camera_pos(self.pos);
        if !fo.is_active() {
            return (self.view_proj_reverse_z(rect), Vec3::ZERO);
        }
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
        let base = if let Some((w, h)) = self.ortho_half(aspect) {
            Mat4::orthographic_rh(-w, w, -h, h, mech::FAR, 0.0)
        } else {
            Mat4::perspective_infinite_reverse_rh(self.fov_deg.to_radians(), aspect, mech::NEAR)
        };
        let proj = self.with_ndc_shift(base);
        let rel_pos = fo.shift_pos(self.pos);
        let vp = (proj.as_dmat4() * self.view_at(rel_pos).as_dmat4()).as_mat4();
        (vp, fo.origin())
    }

    pub fn focus_distance(&self) -> f32 {
        let d = (self.focus - self.pos).length();
        if d.is_finite() { d.max(0.5) } else { 10.0 }
    }

    fn turn_camera(&mut self, dx: f32, dy: f32, prefs: &CameraPrefs, orbit_around_focus: bool) {
        const PITCH_LIMIT: f32 = 1.55;
        self.focus_transition = None;
        let gain = mech::LOOK_DEG_PER_PX.to_radians() * prefs.look_sensitivity.max(0.0);
        let dist = self.focus_distance();
        self.yaw -= dx * gain;
        let pitch_delta = if prefs.invert_y { dy * gain } else { -dy * gain };
        self.pitch = (self.pitch + pitch_delta).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        let dir = self.forward();
        if orbit_around_focus {
            self.pos = self.focus - dir * dist;
        } else {
            self.focus = self.pos + dir * dist;
        }
    }

    /// Turns the camera in fly mode or orbits around `self.focus` in orbit /
    /// locked mode, applying `prefs` sensitivity and Y-axis inversion.
    pub fn rotate(&mut self, dx: f32, dy: f32, prefs: &CameraPrefs) {
        let orbit_mode = self.locked || self.mode == CameraMode::Orbit;
        self.turn_camera(dx, dy, prefs, orbit_mode);
    }

    /// Orbits around `self.focus` regardless of the current camera mode.
    pub fn orbit(&mut self, dx: f32, dy: f32, prefs: &CameraPrefs) {
        self.turn_camera(dx, dy, prefs, true);
    }

    /// Multiplies the distance to `self.focus` by `1 / zoom_factor` (clamped),
    /// leaving the focus point fixed in world space.
    pub fn orbit_zoom(&mut self, zoom_factor: f32) {
        if !zoom_factor.is_finite() || zoom_factor <= 0.0 {
            return;
        }
        self.focus_transition = None;
        let factor = zoom_factor.clamp(0.25, 4.0);
        let (min_d, max_d) = if self.locked { (0.5, 5000.0) } else { (0.6, 300.0) };
        let next_dist = (self.focus_distance() / factor).clamp(min_d, max_d);
        self.pos = self.focus - self.forward() * next_dist;
    }

    pub fn pan(&mut self, dx: f32, dy: f32, prefs: &CameraPrefs) {
        if self.locked {
            return;
        }
        self.focus_transition = None;
        self.mode = CameraMode::Fly;
        let k = self.focus_distance() * mech::PAN_FRACTION_PER_PX * prefs.pan_speed;
        let delta = -self.right() * dx * k + self.up() * dy * k;
        self.pos += delta;
        self.focus += delta;
    }

    /// Wheel zoom, Studio's rule:
    /// each notch moves the camera and its focus point together by
    /// "Camera Mouse Wheel Speed" (15) studs, or "Camera Shift Speed" (0.2)
    /// with Shift held, along the cursor ray when "Zoom to Mouse Position"
    /// is on, else straight ahead. No slow-down near what's under the cursor:
    /// the camera can pass through it. The view direction stays.
    pub fn zoom_toward(&mut self, dir: Vec3, notches: f32, shift: bool, prefs: &CameraPrefs) {
        // Studio Settings > Camera: Scroll Speed, Shift Speed, Scroll
        // Towards Cursor Position (src/studio_settings.rs, passed in).
        let speed = if shift { prefs.shift_speed } else { prefs.scroll_speed };
        if self.locked {
            if !notches.is_finite() {
                return;
            }
            self.focus_transition = None;
            let raw_dist = (self.pos - self.focus).length();
            let cur_dist = if raw_dist.is_finite() {
                raw_dist.clamp(0.5, 5000.0)
            } else {
                10.0
            };
            let new_dist = (cur_dist - speed * notches).clamp(0.5, 5000.0);
            self.pos = self.focus - self.forward() * new_dist;
            return;
        }
        let dir = if prefs.zoom_to_mouse {
            dir
        } else {
            self.forward()
        };
        let delta = dir * speed * notches;
        self.pos += delta;
        self.focus += delta;
    }

    /// WASD/QE movement in camera space; `dir` is (right, up, forward);
    /// `boost` is the acceleration multiplier from holding the keys.
    pub fn fly(&mut self, dir: Vec3, dt: f32, slow: bool, boost: f32, prefs: &CameraPrefs) {
        if self.locked || dir == Vec3::ZERO {
            return;
        }
        self.focus_transition = None;
        self.mode = CameraMode::Fly;
        // Studio Settings > Camera > Camera Speed / Shift Speed (passed in).
        let speed = prefs.fly_speed * boost * if slow { prefs.shift_speed } else { 1.0 };
        // Studio (Studio, then Studio): the key vector (A/D x, Q/E
        // y, W/S z) is normalised, then multiplied by all three columns of
        // the camera's rotation (, the look column
        // negated by the sign mask): Q / E go along the
        // camera's own up axis, not the world's.
        let key = dir.normalize_or_zero();
        let delta = (self.right() * key.x + self.up() * key.y + self.forward() * key.z)
            * speed
            * dt;
        self.pos += delta;
        self.focus += delta;
    }

    /// Frames a bounding sphere.
    pub fn frame(&mut self, center: Vec3, radius: f32) {
        if !center.is_finite() {
            return;
        }
        self.focus_transition = None;
        let r = if radius.is_finite() { radius.max(1.0) } else { 1.0 };
        let dist = (r * mech::FOCUS_DISTANCE_FACTOR)
            / (self.fov_deg.to_radians() * 0.5).tan();
        self.focus = center;
        self.pos = center - self.forward() * dist;
    }

    pub fn ray(&self, rect: Rect, p: Pos2) -> Ray {
        let ndc_x = (p.x - rect.min.x) / rect.width() * 2.0 - 1.0;
        let ndc_y = 1.0 - (p.y - rect.min.y) / rect.height() * 2.0;
        let aspect = rect.width() / rect.height().max(1.0);
        let (vp, origin) = self.camera_relative_view_proj(aspect);
        let inv = if origin != Vec3::ZERO {
            vp.as_dmat4().inverse().as_mat4()
        } else {
            vp.inverse()
        };
        let near = inv * Vec4::new(ndc_x, ndc_y, 0.0, 1.0);
        let far = inv * Vec4::new(ndc_x, ndc_y, 1.0, 1.0);
        let near = near.truncate() / near.w;
        let far = far.truncate() / far.w;
        if self.ortho.is_some() {
            // Parallel rays from the camera plane.
            let ray_origin = if origin != Vec3::ZERO {
                (near.as_dvec3() + origin.as_dvec3()).as_vec3()
            } else {
                near
            };
            return Ray { origin: ray_origin, dir: self.forward() };
        }
        Ray {
            origin: self.pos,
            dir: (far - near).normalize_or(self.forward()),
        }
    }

    pub fn project(&self, rect: Rect, world: Vec3) -> Option<Pos2> {
        let aspect = rect.width() / rect.height().max(1.0);
        let (vp, origin) = self.camera_relative_view_proj(aspect);
        let clip = vp * shifted_pos(world, origin).extend(1.0);
        if clip.w <= 1e-4 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Pos2::new(
            rect.min.x + (ndc.x + 1.0) * 0.5 * rect.width(),
            rect.min.y + (1.0 - ndc.y) * 0.5 * rect.height(),
        ))
    }

    /// World units per screen pixel at a point (to keep gizmos a fixed size).
    pub fn world_per_px(&self, rect: Rect, at: Vec3) -> f32 {
        if let Some((_, h)) = self.ortho_half(rect.width() / rect.height().max(1.0)) {
            return 2.0 * h / rect.height().max(1.0);
        }
        let dist = (at - self.pos).dot(self.forward()).max(0.1);
        2.0 * dist * (self.fov_deg.to_radians() * 0.5).tan() / rect.height().max(1.0)
    }
}

#[cfg(test)]
mod view_selector_tests {
    use super::*;
    #[test]
    fn all_six_views_preserve_focus_distance_and_have_finite_projection() {
        let mut cam = Camera::default();
        cam.focus = Vec3::new(12.0, 8.0, -4.0);
        let focus = cam.focus;
        let distance = cam.pos.distance(focus);
        for direction in [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z] {
            cam.select_view(direction);
            assert!((cam.forward() + direction).length() < 1e-5);
            assert!((cam.pos.distance(focus) - distance).abs() < 1e-4);
            assert_eq!(cam.focus, focus);
            assert!(cam.view().is_finite());
            assert!(cam.view().transform_point3(focus).truncate().length() < 1e-4);
        }
    }

    #[test]
    fn rotate_and_orbit_respect_sensitivity_and_invert_y() {
        let mut base = Camera::default();
        base.yaw = 0.0;
        base.pitch = 0.0;
        let mut scaled = base.clone();
        let mut inverted = base.clone();

        base.rotate(100.0, 40.0, &CameraPrefs::default());
        scaled.rotate(
            100.0,
            40.0,
            &CameraPrefs { look_sensitivity: 0.25, ..CameraPrefs::default() },
        );
        inverted.rotate(
            100.0,
            40.0,
            &CameraPrefs { look_sensitivity: 0.5, invert_y: true, ..CameraPrefs::default() },
        );

        assert!((scaled.yaw - base.yaw * 0.25).abs() < 1e-5);
        assert!((scaled.pitch - base.pitch * 0.25).abs() < 1e-5);
        assert!((inverted.yaw - base.yaw * 0.5).abs() < 1e-5);
        assert!((inverted.pitch + base.pitch * 0.5).abs() < 1e-5);

        let mut orb = Camera::default();
        orb.yaw = 0.0;
        orb.pitch = 0.0;
        let focus = orb.focus;
        orb.orbit(
            80.0,
            20.0,
            &CameraPrefs { look_sensitivity: 0.1, invert_y: true, ..CameraPrefs::default() },
        );
        assert_eq!(orb.focus, focus);
        assert!((orb.yaw + (80.0 * 0.1 * mech::LOOK_DEG_PER_PX).to_radians()).abs() < 1e-5);
        assert!((orb.pitch - (20.0 * 0.1 * mech::LOOK_DEG_PER_PX).to_radians()).abs() < 1e-5);
    }
}

#[cfg(test)]
mod lock_camera_tests {
    use super::*;

    #[test]
    fn set_lock_target_pos_follows_and_preserves_orientation_and_distance() {
        let mut cam = Camera::default();
        cam.yaw = 0.6;
        cam.pitch = -0.35;
        cam.focus = Vec3::new(1.0, 2.0, 3.0);
        cam.pos = cam.focus - cam.forward() * 18.0;
        cam.locked = true;

        let fwd_before = cam.forward();
        let target = Vec3::new(42.0, -7.5, 19.0);
        cam.set_lock_target_pos(target);

        assert_eq!(cam.focus, target);
        assert!((cam.forward() - fwd_before).length() < 1e-5);
        assert!(((cam.pos - cam.focus).length() - 18.0).abs() < 1e-4);
    }

    #[test]
    fn orbit_and_zoom_work_while_locked() {
        let mut cam = Camera::default();
        let target = Vec3::new(5.0, 4.0, -3.0);
        cam.frame(target, 4.0);
        cam.mode = CameraMode::Fly;
        cam.locked = true;
        let dist0 = (cam.pos - cam.focus).length();
        let yaw0 = cam.yaw;

        // rotate() while locked must orbit around focus without moving focus.
        cam.rotate(90.0, 20.0, &CameraPrefs::default());
        assert_eq!(cam.focus, target);
        assert!((cam.yaw - yaw0).abs() > 1e-3);
        assert!(((cam.pos - cam.focus).length() - dist0).abs() < 1e-4);

        // zoom_toward() while locked changes distance to focus without moving focus.
        cam.zoom_toward(Vec3::X, 0.5, false, &CameraPrefs::default());
        assert_eq!(cam.focus, target);
        let dist1 = (cam.pos - cam.focus).length();
        assert!(dist1 < dist0);

        // orbit_zoom() while locked also keeps focus fixed.
        cam.orbit_zoom(0.5);
        assert_eq!(cam.focus, target);
        assert!((cam.pos - cam.focus).length() > dist1);
    }

    #[test]
    fn pan_and_fly_blocked_while_locked_and_exit_orbit_when_unlocked() {
        let mut cam = Camera::default();
        cam.frame(Vec3::new(10.0, 0.0, 0.0), 3.0);
        cam.mode = CameraMode::Orbit;
        cam.locked = true;
        let pos0 = cam.pos;
        let focus0 = cam.focus;

        cam.pan(120.0, -60.0, &CameraPrefs::default());
        cam.fly(Vec3::new(1.0, 0.5, 1.0), 0.2, false, 1.0, &CameraPrefs::default());
        assert_eq!(cam.pos, pos0);
        assert_eq!(cam.focus, focus0);
        assert_eq!(cam.mode, CameraMode::Orbit);

        // Unlocking and flying exits Orbit back to Fly.
        cam.locked = false;
        cam.fly(Vec3::Z, 0.1, false, 1.0, &CameraPrefs::default());
        assert_eq!(cam.mode, CameraMode::Fly);
        assert_ne!(cam.pos, pos0);

        // Panning also exits Orbit back to Fly.
        cam.mode = CameraMode::Orbit;
        cam.pan(25.0, 10.0, &CameraPrefs::default());
        assert_eq!(cam.mode, CameraMode::Fly);
    }

    #[test]
    fn set_lock_target_pos_ignores_nan_and_inf() {
        let mut cam = Camera::default();
        let target = Vec3::new(3.0, 4.0, 5.0);
        cam.frame(target, 2.0);
        cam.locked = true;
        let pos0 = cam.pos;
        let focus0 = cam.focus;

        cam.set_lock_target_pos(Vec3::new(f32::NAN, 0.0, 0.0));
        assert_eq!(cam.pos, pos0);
        assert_eq!(cam.focus, focus0);

        cam.set_lock_target_pos(Vec3::new(0.0, f32::INFINITY, 0.0));
        assert_eq!(cam.pos, pos0);
        assert_eq!(cam.focus, focus0);

        cam.set_lock_target_pos(Vec3::new(0.0, 0.0, f32::NEG_INFINITY));
        assert_eq!(cam.pos, pos0);
        assert_eq!(cam.focus, focus0);
    }

    #[test]
    fn advance_view_clears_focus_transition_while_locked() {
        let mut cam = Camera::default();
        cam.animate_focus(Vec3::new(20.0, 5.0, -10.0), 3.0);
        assert!(cam.focus_transition.is_some());
        cam.locked = true;
        let pos0 = cam.pos;
        let focus0 = cam.focus;

        let moved = cam.advance_view(0.1);
        assert!(!moved);
        assert!(cam.focus_transition.is_none());
        assert_eq!(cam.pos, pos0);
        assert_eq!(cam.focus, focus0);
    }
}

#[cfg(test)]
mod far_origin_tests {
    use super::*;

    #[test]
    fn near_origin_keeps_zero_shift_and_matches_view_proj_exactly() {
        let mut cam = Camera::default();
        cam.pos = Vec3::new(120.0, 45.0, -300.0);
        cam.yaw = 0.35;
        cam.pitch = -0.2;
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let aspect = rect.width() / rect.height();

        let fo = FarOrigin::from_camera_pos(cam.pos);
        assert!(!fo.is_active());
        assert_eq!(fo.origin(), Vec3::ZERO);
        assert_eq!(FarOrigin::snapped(cam.pos, FarOrigin::SNAP_CELL), FarOrigin::ZERO);

        let (rel_vp, origin) = cam.camera_relative_view_proj(aspect);
        assert_eq!(origin, Vec3::ZERO);
        assert_eq!(rel_vp, cam.view_proj(rect));

        let (rel_vp_rz, origin_rz) = cam.camera_relative_view_proj_reverse_z(rect);
        assert_eq!(origin_rz, Vec3::ZERO);
        assert_eq!(rel_vp_rz, cam.view_proj_reverse_z(rect));

        let part = Vec3::new(122.0, 45.0, -300.0);
        assert_eq!(shifted_pos(part, origin), part);
    }

    #[test]
    fn far_origin_projects_adjacent_part_with_sub_millimeter_precision_and_finite_ndc() {
        let cam_pos = Vec3::new(100_000.0, 50_000.0, -250_000.0);
        let part_pos = Vec3::new(100_002.0, 50_000.0, -250_000.0);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let aspect = rect.width() / rect.height();

        // Point the camera straight toward +X so the adjacent part 2 studs away
        // sits dead-center on the optical axis.
        let mut far_cam = Camera::default();
        far_cam.pos = cam_pos;
        far_cam.yaw = -std::f32::consts::FRAC_PI_2;
        far_cam.pitch = 0.0;
        far_cam.focus = part_pos;

        // Reference camera at the world origin with identical relative offset (+2, 0, 0).
        let mut ref_cam = far_cam.clone();
        ref_cam.pos = Vec3::ZERO;
        ref_cam.focus = Vec3::new(2.0, 0.0, 0.0);

        let fo = FarOrigin::from_camera_pos(far_cam.pos);
        assert!(fo.is_active());
        assert_eq!(fo.origin(), cam_pos);

        let rel_part = shifted_pos(part_pos, fo.origin());
        assert!((rel_part - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-6);

        let (far_vp, origin) = far_cam.camera_relative_view_proj(aspect);
        let ref_vp = ref_cam.view_proj(rect);

        let far_clip = far_vp * shifted_pos(part_pos, origin).extend(1.0);
        let ref_clip = ref_vp * Vec3::new(2.0, 0.0, 0.0).extend(1.0);
        assert!(far_clip.is_finite());
        assert!(far_clip.w > 0.0);

        let far_ndc = far_clip.truncate() / far_clip.w;
        let ref_ndc = ref_clip.truncate() / ref_clip.w;
        assert!(far_ndc.is_finite());
        // Sub-millimeter agreement at 2 studs distance (< 5e-4 NDC error; actual is < 1e-5).
        assert!(
            (far_ndc - ref_ndc).length() < 1e-4,
            "far_ndc={far_ndc:?} diverged from ref_ndc={ref_ndc:?}"
        );

        // Reverse-Z projection must also remain finite and match reference precision.
        let (far_vp_rz, origin_rz) = far_cam.camera_relative_view_proj_reverse_z(rect);
        let ref_vp_rz = ref_cam.view_proj_reverse_z(rect);
        let far_clip_rz = far_vp_rz * shifted_pos(part_pos, origin_rz).extend(1.0);
        let ref_clip_rz = ref_vp_rz * Vec3::new(2.0, 0.0, 0.0).extend(1.0);
        let far_ndc_rz = far_clip_rz.truncate() / far_clip_rz.w;
        let ref_ndc_rz = ref_clip_rz.truncate() / ref_clip_rz.w;
        assert!(far_ndc_rz.is_finite());
        assert!((far_ndc_rz - ref_ndc_rz).length() < 1e-4);

        // Camera::project() and Camera::ray() stay accurate at far origin too.
        let far_px = far_cam.project(rect, part_pos).expect("adjacent part in front of camera");
        let ref_px = ref_cam.project(rect, Vec3::new(2.0, 0.0, 0.0)).expect("reference part in front");
        assert!((far_px.x - ref_px.x).abs() < 1e-2);
        assert!((far_px.y - ref_px.y).abs() < 1e-2);
        let ray = far_cam.ray(rect, far_px);
        assert!(ray.origin == cam_pos && ray.dir.is_finite());
        assert!((ray.dir - Vec3::X).length() < 1e-4);
    }

    #[test]
    fn snapped_far_origin_preserves_sub_millimeter_relative_offsets() {
        let cam_pos = Vec3::new(100_000.0, 50_000.0, -250_000.0);
        let part_pos = Vec3::new(100_002.0, 50_000.0, -250_000.0);
        let fo = FarOrigin::snapped(cam_pos, FarOrigin::SNAP_CELL);
        assert!(fo.is_active());
        let rel_cam = fo.shift_pos(cam_pos);
        let rel_part = fo.shift_pos(part_pos);
        // Snapped origin keeps both camera and adjacent part within half a cell per axis.
        assert!(rel_cam.abs().max_element() <= FarOrigin::SNAP_CELL * 0.5 + 1e-3);
        assert!(((rel_part - rel_cam) - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-4);
    }
}
