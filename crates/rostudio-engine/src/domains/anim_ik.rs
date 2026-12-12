//! IKControl: inverse kinematics on Motor6D and skinned Bone chains, run every
//! frame after the Animator's tracks have written their Transforms (the Animator
//! frame hook runs them after the tracks, anim.rs `animate`), plus clean-room
//! Animator root motion delta extraction.
//!
//! Measured in Studio 0.746 through an offline Studio (R15 right arm, ChainRoot
//! RightUpperArm, EndEffector RightHand):
//!
//! - The chain is the joints from the ChainRoot's joint down to the
//!   EndEffector's; its nodes are those joints' frames (Part0 · C0 ·
//!   Transform for Motor6D, or Parent · CFrame · Transform for Bone).
//!   GetChainCount = joints − 1 (2 for the arm), GetChainLength = the summed
//!   distances between the nodes (1.643), GetNodeWorldCFrame /
//!   GetNodeLocalCFrame take node indices 1 … count + 1 (anything else gives
//!   identity), the local frame of node 1 being in the chain's parent part.
//! - GetRawFinalTarget is where the last node has to go: the target
//!   position (plus Offset) with the effector's current rotation (Position)
//!   or the target's rotation (Transform / Rotation), carried back to the
//!   last joint. Identity until the first solve.
//! - GetSmoothedFinalTarget follows it with a critically damped spring of
//!   ω = 2 / SmoothTime (Unity-style SmoothDamp: 0.428 of the way after one
//!   0.0375 s frame at the default 0.05 s, as measured).
//! - An unreachable target leaves the arm 0.9913 of fully stretched (wrist
//!   1.6288 of 1.6431 from the shoulder); a reachable one puts the effector
//!   exactly on it. Position keeps the end joint's Transform; Transform and
//!   Rotation also turn it to the target's rotation; LookAt points the
//!   effector's LookVector at the target.
//! - The solve starts from the joints' current Transforms: with no track
//!   playing nothing resets them, so a disabled or zero-weight control
//!   leaves the last solved pose, as Studio does.
//!
//! The solver itself is FABRIK on the node positions (with the Pole, when
//! set, choosing the bend plane), turned back into joint rotations; Studio's
//! own iteration details are not reproduced bit for bit.

use std::collections::HashMap;

use glam::{EulerRot, Mat3, Quat, Vec3};
use mlua::{Lua, Value};
use rbx_dom_weak::types::{CFrame, Ref, Variant};

use rostudio_core::doc::{self, Document};
use rostudio_core::math::Xform;

pub const REACH: f32 = 0.9913;
/// Maximum per-frame root motion translation magnitude (studs) before clamping.
pub const MAX_ROOT_MOTION_TRANSLATION: f32 = 100.0;

pub fn ident() -> Xform {
    Xform { pos: Vec3::ZERO, rot: Mat3::IDENTITY }
}
pub fn mul(a: &Xform, b: &Xform) -> Xform {
    Xform { pos: a.pos + a.rot * b.pos, rot: a.rot * b.rot }
}
#[inline]
fn is_finite_vec3(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}
#[inline]
fn is_finite_mat3(m: Mat3) -> bool {
    is_finite_vec3(m.x_axis) && is_finite_vec3(m.y_axis) && is_finite_vec3(m.z_axis)
}
#[inline]
pub fn is_finite_xform(x: &Xform) -> bool {
    is_finite_vec3(x.pos) && is_finite_mat3(x.rot)
}
fn safe_quat_from_mat3(m: Mat3) -> Quat {
    if !is_finite_mat3(m) {
        return Quat::IDENTITY;
    }
    let x = m.x_axis.normalize_or_zero();
    if x == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let y = (m.y_axis - x * x.dot(m.y_axis)).normalize_or_zero();
    if y == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let z = x.cross(y);
    let q = Quat::from_mat3(&Mat3::from_cols(x, y, z));
    if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}
fn safe_rotation_arc(from: Vec3, to: Vec3) -> Quat {
    if !is_finite_vec3(from) || !is_finite_vec3(to) {
        return Quat::IDENTITY;
    }
    let a = from.normalize_or_zero();
    let b = to.normalize_or_zero();
    if a == Vec3::ZERO || b == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let q = Quat::from_rotation_arc(a, b);
    if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}
fn ortho(m: Mat3) -> Mat3 {
    Mat3::from_quat(safe_quat_from_mat3(m))
}
fn sanitize_xform(x: Xform) -> Xform {
    let pos = if is_finite_vec3(x.pos) { x.pos } else { Vec3::ZERO };
    let rot = if is_finite_mat3(x.rot) { ortho(x.rot) } else { Mat3::IDENTITY };
    Xform { pos, rot }
}
fn cf(d: &Document, r: Ref, k: &str) -> Option<Xform> {
    match d.prop(r, k) {
        Some(Variant::CFrame(c)) => Some(Xform::from_cframe(&c)),
        _ => None,
    }
}
fn cf_or(d: &Document, r: Ref, k: &str) -> Xform {
    cf(d, r, k).unwrap_or_else(ident)
}
fn refp(d: &Document, r: Ref, k: &str) -> Option<Ref> {
    match d.prop(r, k) {
        Some(Variant::Ref(x)) if x.is_some() && d.exists(x) => Some(x),
        _ => None,
    }
}
fn num(d: &Document, r: Ref, k: &str, def: f32) -> f32 {
    rostudio_render::scene::f32_of(d.prop(r, k)).unwrap_or(def)
}
fn is_a(d: &Document, r: Ref, base: &str) -> bool {
    d.class_of(r).is_some_and(|c| doc::is_a(&c, base))
}
fn rot_lerp(a: Mat3, b: Mat3, t: f32) -> Mat3 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let qa = safe_quat_from_mat3(a);
    let qb = safe_quat_from_mat3(b);
    Mat3::from_quat(qa.slerp(qb, t).normalize())
}
fn xf_lerp(a: &Xform, b: &Xform, t: f32) -> Xform {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let pa = if is_finite_vec3(a.pos) { a.pos } else { Vec3::ZERO };
    let pb = if is_finite_vec3(b.pos) { b.pos } else { pa };
    Xform { pos: pa.lerp(pb, t), rot: rot_lerp(a.rot, b.rot, t) }
}

/// One joint of a chain (either a `Motor6D`/`AnimationConstraint` or a skinned `Bone`).
#[derive(Clone, Copy)]
pub struct Link {
    pub motor: Ref,
    pub part0: Ref,
    #[allow(dead_code)]
    pub part1: Ref,
    pub c0: Xform,
    pub c1: Xform,
    pub t: Xform,
}

/// Resolves the joint link driving `part`:
/// - For a skinned `Bone`, returns the `Bone` itself as a link from its parent
///   `Bone` or `BasePart` (folding any intermediate non-Bone `Attachment`s).
/// - For a `BasePart`, searches `scope`'s descendants for an enabled animated
///   joint (`Motor6D` / `AnimationConstraint`) whose `Part1` is `part`.
fn joint_above(d: &Document, scope: Ref, part: Ref) -> Option<Link> {
    if part.is_none() || !d.exists(part) {
        return None;
    }
    if is_a(d, part, "Bone") {
        let mut c0 = sanitize_xform(cf_or(d, part, "CFrame"));
        let mut parent = d.dom.get_by_ref(part)?.parent();
        let mut hops = 0usize;
        while parent.is_some() && hops < 32 {
            hops += 1;
            if is_a(d, parent, "Bone") || is_a(d, parent, "BasePart") {
                return Some(Link {
                    motor: part,
                    part0: parent,
                    part1: part,
                    c0,
                    c1: ident(),
                    t: sanitize_xform(cf_or(d, part, "Transform")),
                });
            }
            if is_a(d, parent, "Attachment") {
                c0 = mul(&sanitize_xform(cf_or(d, parent, "CFrame")), &c0);
                parent = d.dom.get_by_ref(parent)?.parent();
                continue;
            }
            break;
        }
        return None;
    }
    if scope.is_none() || !d.exists(scope) {
        return None;
    }
    d.dom.descendants_of(scope).find_map(|i| {
        if !crate::rig::is_animated_joint(&i.class) {
            return None;
        }
        let r = i.referent();
        if matches!(d.prop(r, "Enabled"), Some(Variant::Bool(false))) {
            return None;
        }
        let (p0, p1, c0, c1) = rostudio_core::body::joint_frames(d, r)?;
        if p1 != part {
            return None;
        }
        Some(Link {
            motor: r,
            part0: p0,
            part1: p1,
            c0: sanitize_xform(c0),
            c1: sanitize_xform(c1),
            t: sanitize_xform(cf_or(d, r, "Transform")),
        })
    })
}

/// The model a rig part/bone belongs to (its topmost Model ancestor below
/// Workspace / the root, or topmost non-Workspace container such as a standalone
/// skinned MeshPart), for finding joints.
fn rig_scope(d: &Document, part: Ref) -> Option<Ref> {
    if part.is_none() || !d.exists(part) {
        return None;
    }
    let mut best_model = None;
    let mut top = d.dom.get_by_ref(part).map(|i| i.parent()).unwrap_or(part);
    if top.is_none() || !d.exists(top) {
        return None;
    }
    let mut cur = top;
    while let Some(i) = d.dom.get_by_ref(cur) {
        if i.class == "Model" {
            best_model = Some(cur);
        }
        let p = i.parent();
        if p.is_none() || d.class_of(p).is_some_and(|c| c == "Workspace" || c == "DataModel") {
            if !matches!(i.class.as_str(), "Workspace" | "DataModel") {
                top = cur;
            }
            break;
        }
        top = cur;
        cur = p;
    }
    let best = best_model.unwrap_or(top);
    (best.is_some() && d.exists(best)).then_some(best)
}

/// Joint constraint on a chain link (BallSocketConstraint / HingeConstraint).
#[derive(Clone, Copy)]
enum JointLimit {
    BallSocket {
        a0: Xform,
        a1: Xform,
        limits: bool,
        upper: f32,
        twist_limits: bool,
        twist_lo: f32,
        twist_hi: f32,
    },
    Hinge {
        a0: Xform,
        a1: Xform,
        limits: bool,
        lo: f32,
        hi: f32,
    },
}

fn link_constraints(d: &Document, scope: Ref, links: &[Link]) -> Vec<Option<JointLimit>> {
    let mut out = vec![None; links.len()];
    if scope.is_none() || !d.exists(scope) {
        return out;
    }
    for i in d.dom.descendants_of(scope) {
        let cls = i.class.as_str();
        if cls != "BallSocketConstraint" && cls != "HingeConstraint" {
            continue;
        }
        let r = i.referent();
        if matches!(d.prop(r, "Enabled"), Some(Variant::Bool(false))) {
            continue;
        }
        let (Some(att0), Some(att1)) = (refp(d, r, "Attachment0"), refp(d, r, "Attachment1")) else {
            continue;
        };
        let (Some(p0), Some(p1)) = (
            d.dom.get_by_ref(att0).map(|x| x.parent()),
            d.dom.get_by_ref(att1).map(|x| x.parent()),
        ) else {
            continue;
        };
        let (f0, f1) = (sanitize_xform(cf_or(d, att0, "CFrame")), sanitize_xform(cf_or(d, att1, "CFrame")));
        for (idx, l) in links.iter().enumerate() {
            if out[idx].is_some() {
                continue;
            }
            let (a0, a1) = if p0 == l.part0 && p1 == l.part1 {
                (f0, f1)
            } else if p0 == l.part1 && p1 == l.part0 {
                (f1, f0)
            } else {
                continue;
            };
            let limits = matches!(d.prop(r, "LimitsEnabled"), Some(Variant::Bool(true)));
            if cls == "BallSocketConstraint" {
                let twist_limits = matches!(d.prop(r, "TwistLimitsEnabled"), Some(Variant::Bool(true)));
                if !limits && !twist_limits {
                    continue;
                }
                let upper = num(d, r, "UpperAngle", 45.0);
                let upper = if upper.is_finite() { upper.clamp(0.0, 180.0).to_radians() } else { 45.0_f32.to_radians() };
                let twist_lo = num(d, r, "TwistLowerAngle", -45.0);
                let twist_lo = if twist_lo.is_finite() { twist_lo.to_radians() } else { -45.0_f32.to_radians() };
                let twist_hi = num(d, r, "TwistUpperAngle", 45.0);
                let twist_hi = if twist_hi.is_finite() { twist_hi.to_radians() } else { 45.0_f32.to_radians() };
                out[idx] = Some(JointLimit::BallSocket { a0, a1, limits, upper, twist_limits, twist_lo, twist_hi });
            } else {
                let lo = num(d, r, "LowerAngle", -45.0);
                let lo = if lo.is_finite() { lo.to_radians() } else { -45.0_f32.to_radians() };
                let hi = num(d, r, "UpperAngle", 45.0);
                let hi = if hi.is_finite() { hi.to_radians() } else { 45.0_f32.to_radians() };
                out[idx] = Some(JointLimit::Hinge { a0, a1, limits, lo, hi });
            }
        }
    }
    out
}

/// Enforces BallSocketConstraint / HingeConstraint limits on a link's Transform rotation.
/// Both constraints use the attachment's primary X axis.
fn clamp_link(l: &mut Link, lim: Option<JointLimit>) {
    let Some(lim) = lim else { return };
    let (a0, a1) = match lim {
        JointLimit::BallSocket { a0, a1, .. } | JointLimit::Hinge { a0, a1, .. } => (a0, a1),
    };
    // Part1 = Part0 * C0 * T * C1^-1 => A1_in_A0 = A0^-1 * C0 * T * C1^-1 * A1
    let rel_rot = a0.rot.transpose() * l.c0.rot * l.t.rot * l.c1.rot.transpose() * a1.rot;
    let mut q = safe_quat_from_mat3(rel_rot);
    if q.w < 0.0 {
        q = -q;
    }
    // Swing-twist decomposition about local X axis: q = q_swing * q_twist
    let mut q_twist = Quat::from_xyzw(q.x, 0.0, 0.0, q.w);
    let t_len = q_twist.length();
    q_twist = if t_len > 1e-6 && t_len.is_finite() { q_twist / t_len } else { Quat::IDENTITY };
    let mut twist_ang = 2.0 * q_twist.x.atan2(q_twist.w);
    if !twist_ang.is_finite() {
        twist_ang = 0.0;
    }
    if twist_ang > std::f32::consts::PI {
        twist_ang -= std::f32::consts::TAU;
    } else if twist_ang < -std::f32::consts::PI {
        twist_ang += std::f32::consts::TAU;
    }
    let q_clamped = match lim {
        JointLimit::Hinge { limits, lo, hi, .. } => {
            let a = if limits { twist_ang.clamp(lo.min(hi), lo.max(hi)) } else { twist_ang };
            Quat::from_rotation_x(a)
        }
        JointLimit::BallSocket { limits, upper, twist_limits, twist_lo, twist_hi, .. } => {
            let raw_swing = q * q_twist.conjugate();
            let mut q_swing = if raw_swing.is_finite() && raw_swing.length_squared() > 1e-12 {
                raw_swing.normalize()
            } else {
                Quat::IDENTITY
            };
            if q_swing.w < 0.0 {
                q_swing = -q_swing;
            }
            if limits {
                let (axis, ang) = q_swing.to_axis_angle();
                if ang.is_finite() && is_finite_vec3(axis) && axis.length_squared() > 1e-12 && ang > upper {
                    q_swing = Quat::from_axis_angle(axis.normalize(), upper);
                }
            }
            let tw = if twist_limits {
                twist_ang.clamp(twist_lo.min(twist_hi), twist_lo.max(twist_hi))
            } else {
                twist_ang
            };
            let combined = q_swing * Quat::from_rotation_x(tw);
            if combined.is_finite() && combined.length_squared() > 1e-12 {
                combined.normalize()
            } else {
                Quat::IDENTITY
            }
        }
    };
    let clamped_mat = Mat3::from_quat(q_clamped);
    l.t.rot = ortho(l.c0.rot.transpose() * a0.rot * clamped_mat * a1.rot.transpose() * l.c1.rot);
}

/// World frame of a part or bone from its joints' Transforms (forward kinematics
/// up to a part no Motor6D or Bone holds), so a server-side rig whose parts sit
/// in the rest pose still solves from the animated one.
fn world_of(d: &Document, scope: Ref, part: Ref, depth: usize) -> Xform {
    if depth < 32 {
        if let Some(j) = joint_above(d, scope, part) {
            let p0 = world_of(d, scope, j.part0, depth + 1);
            return mul(&mul(&mul(&p0, &j.c0), &j.t), &j.c1.inverse());
        }
    }
    sanitize_xform(cf_or(d, part, "CFrame"))
}

/// The effector: its part or Bone, and its offset frame in that part/Bone.
fn effector(d: &Document, ik: Ref) -> Option<(Ref, Xform)> {
    let e = refp(d, ik, "EndEffector")?;
    let raw_extra = cf_or(d, ik, "EndEffectorOffset");
    if !is_finite_xform(&raw_extra) {
        return None;
    }
    let extra = sanitize_xform(raw_extra);
    // Check Bone before Attachment because Bone inherits from Attachment.
    if is_a(d, e, "Bone") || is_a(d, e, "BasePart") {
        return Some((e, extra));
    }
    if is_a(d, e, "Attachment") {
        let mut acc = sanitize_xform(cf_or(d, e, "CFrame"));
        let mut p = d.dom.get_by_ref(e)?.parent();
        let mut hops = 0usize;
        while p.is_some() && hops < 32 {
            hops += 1;
            if is_a(d, p, "Bone") || is_a(d, p, "BasePart") {
                return Some((p, mul(&acc, &extra)));
            }
            if is_a(d, p, "Attachment") {
                acc = mul(&sanitize_xform(cf_or(d, p, "CFrame")), &acc);
                p = d.dom.get_by_ref(p)?.parent();
                continue;
            }
            break;
        }
    }
    None
}

/// The chain from the ChainRoot's joint down to the effector part/Bone's, root first.
/// Supports Motor6D chains, skinned Bone chains, and hybrid Motor6D -> Bone chains.
pub fn chain(d: &Document, ik: Ref) -> Option<(Ref, Vec<Link>, Ref, Xform)> {
    let raw_root = refp(d, ik, "ChainRoot")?;
    let root = if is_a(d, raw_root, "Attachment") && !is_a(d, raw_root, "Bone") {
        let mut p = d.dom.get_by_ref(raw_root)?.parent();
        let mut hops = 0usize;
        while p.is_some() && hops < 32 && is_a(d, p, "Attachment") && !is_a(d, p, "Bone") {
            hops += 1;
            p = d.dom.get_by_ref(p)?.parent();
        }
        if is_a(d, p, "Bone") || is_a(d, p, "BasePart") {
            p
        } else {
            return None;
        }
    } else {
        raw_root
    };
    let (eff, eoff) = effector(d, ik)?;
    let scope = rig_scope(d, eff)?;
    let mut links = Vec::new();
    let mut part = eff;
    // A ChainRoot that is the effector itself (or a Bone / Attachment
    // root) still needs one joint: the effector's own.
    loop {
        let j = joint_above(d, scope, part)?;
        if links.iter().any(|l: &Link| l.motor == j.motor) {
            return None;
        }
        links.push(j);
        if part == root {
            break;
        }
        if links.len() >= 64 {
            return None;
        }
        part = j.part0;
        if part == root {
            if let Some(j) = joint_above(d, scope, part) {
                if !links.iter().any(|l: &Link| l.motor == j.motor) {
                    links.push(j);
                }
            }
            break;
        }
    }
    links.reverse();
    Some((scope, links, eff, eoff))
}

/// Node world frames (joint frames Part0 · C0 · Transform) for a chain.
pub fn nodes(d: &Document, scope: Ref, links: &[Link]) -> (Xform, Vec<Xform>) {
    let base = links.first().map(|l| world_of(d, scope, l.part0, 0)).unwrap_or_else(ident);
    let mut out = Vec::with_capacity(links.len());
    let mut p0 = base;
    for l in links {
        let n = mul(&mul(&p0, &l.c0), &l.t);
        out.push(n);
        p0 = mul(&n, &l.c1.inverse());
    }
    (base, out)
}

fn target_frame(d: &Document, ik: Ref) -> Option<Xform> {
    let t = refp(d, ik, "Target")?;
    let base = if is_a(d, t, "BasePart") {
        cf_or(d, t, "CFrame")
    } else if is_a(d, t, "Attachment") {
        rostudio_core::attachment::world(d, t, true)?
    } else if is_a(d, t, "Model") {
        let pp = refp(d, t, "PrimaryPart")?;
        cf_or(d, pp, "CFrame")
    } else {
        return None;
    };
    let offset = cf_or(d, ik, "Offset");
    if !is_finite_xform(&base) || !is_finite_xform(&offset) {
        return None;
    }
    let out = mul(&sanitize_xform(base), &sanitize_xform(offset));
    is_finite_xform(&out).then_some(out)
}

fn pole_point(d: &Document, ik: Ref) -> Option<Vec3> {
    let p = refp(d, ik, "Pole")?;
    let pos = if is_a(d, p, "BasePart") {
        cf_or(d, p, "CFrame").pos
    } else if is_a(d, p, "Attachment") {
        rostudio_core::attachment::world(d, p, true)?.pos
    } else {
        return None;
    };
    is_finite_vec3(pos).then_some(pos)
}

/// FABRIK on node positions: `pts[0]` stays, the last goes to `goal`.
fn fabrik(pts: &mut [Vec3], goal: Vec3, pole: Option<Vec3>) {
    let n = pts.len();
    if n < 2 || !is_finite_vec3(goal) || pts.iter().any(|p| !is_finite_vec3(*p)) {
        return;
    }
    let lens: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1] - pts[i]).length()).collect();
    let total: f32 = lens.iter().sum();
    if !total.is_finite() || total <= 1e-6 {
        return;
    }
    let base = pts[0];
    let mut goal = goal;
    let to = goal - base;
    let to_len = to.length();
    if !to_len.is_finite() {
        return;
    }
    if to_len > total * REACH {
        goal = base + to.normalize_or_zero() * total * REACH;
    }
    // Bend plane from the pole: each middle node turned about the
    // root-goal line to face it.
    if let Some(pole) = pole.filter(|p| is_finite_vec3(*p)) {
        let axis = (goal - base).normalize_or_zero();
        if axis != Vec3::ZERO {
            let proj = |p: Vec3| {
                let v = p - base;
                v - axis * v.dot(axis)
            };
            let b = proj(pole);
            if b.length() > 1e-5 {
                let b_dir = b.normalize();
                for i in 1..n - 1 {
                    let a = proj(pts[i]);
                    if a.length() > 1e-5 {
                        let q = safe_rotation_arc(a, b_dir);
                        pts[i] = base + q * (pts[i] - base);
                    } else {
                        // Collinear chain: nudge middle node toward the pole plane.
                        pts[i] += b_dir * (total * 1e-3);
                    }
                }
            }
        }
    }
    for _ in 0..24 {
        if (pts[n - 1] - goal).length() < 1e-4 {
            break;
        }
        pts[n - 1] = goal;
        for i in (0..n - 1).rev() {
            let dir = (pts[i] - pts[i + 1]).normalize_or_zero();
            pts[i] = pts[i + 1] + dir * lens[i];
        }
        pts[0] = base;
        for i in 0..n - 1 {
            let dir = (pts[i + 1] - pts[i]).normalize_or_zero();
            pts[i + 1] = pts[i] + dir * lens[i];
        }
    }
}

/// Per-control state kept between frames.
#[derive(Default, Clone)]
pub struct IkState {
    pub raw: Option<Xform>,
    pub smoothed: Option<Xform>,
    pub vel: Vec3,
}

/// Turns joint `i` so the world rotation `q` (about its node) applies to
/// everything below it.
fn turn(links: &mut [Link], i: usize, q: Quat, p0w: &Xform) {
    if !q.is_finite() || q.length_squared() <= 1e-12 {
        return;
    }
    let l = &mut links[i];
    let n = mul(&mul(p0w, &l.c0), &l.t);
    let rot = ortho(Mat3::from_quat(q.normalize()) * n.rot);
    let new_n = Xform { pos: n.pos, rot };
    let next = mul(&mul(p0w, &l.c0).inverse(), &new_n);
    if is_finite_xform(&next) {
        l.t = Xform { pos: next.pos, rot: ortho(next.rot) };
    }
}

fn p0_world(base: &Xform, links: &[Link], i: usize) -> Xform {
    let mut p0 = *base;
    for l in &links[..i] {
        p0 = mul(&mul(&mul(&p0, &l.c0), &l.t), &l.c1.inverse());
    }
    p0
}

/// Solves one control; returns the joints' new Transforms.
pub fn solve(d: &Document, ik: Ref, st: &mut IkState, dt: f32) -> Option<Vec<(Ref, Xform)>> {
    if !d.exists(ik) || matches!(d.prop(ik, "Enabled"), Some(Variant::Bool(false))) {
        return None;
    }
    let target = target_frame(d, ik)?;
    let (scope, links0, _eff, eoff) = chain(d, ik)?;
    if links0.is_empty() {
        return None;
    }
    let raw_weight = num(d, ik, "Weight", 1.0);
    if !raw_weight.is_finite() || raw_weight <= 0.0 {
        return None;
    }
    let weight = raw_weight.clamp(0.0, 1.0);
    let raw_smooth = num(d, ik, "SmoothTime", 0.05);
    let smooth_time = if raw_smooth.is_finite() { raw_smooth.max(0.0) } else { 0.0 };
    let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    let kind = match d.prop(ik, "Type") {
        Some(Variant::Enum(e)) => e.to_u32(),
        _ => 0,
    };
    // Enum.IKControlType: Transform 0, Position 1, Rotation 2, LookAt 3.
    let mut links = links0.clone();
    let limits = link_constraints(d, scope, &links);
    let has_limits = limits.iter().any(Option::is_some);
    let last = links.len() - 1;
    let (base, ns) = nodes(d, scope, &links);
    if !is_finite_xform(&base) || ns.iter().any(|n| !is_finite_xform(n)) {
        return None;
    }
    // Effector frame relative to the last node (rigid: below it).
    let eff_rel = mul(&links[last].c1.inverse(), &eoff);
    let eff_world = mul(&ns[last], &eff_rel);
    // Raw final target (Studio 0.748):
    // - LookAt: world target position with identity rotation.
    // - Rotation: current effector position with target rotation, carried back to last node.
    // - Position: target position with current effector rotation, carried back to last node.
    // - Transform: target position & rotation, carried back to last node.
    // For Position/Transform/Rotation, Weight blends raw from current last-node frame to target.
    let raw = if kind == 3 {
        Xform { pos: target.pos, rot: Mat3::IDENTITY }
    } else {
        let want_pos = if kind == 2 { eff_world.pos } else { target.pos };
        let want_rot = if kind == 1 { eff_world.rot } else { target.rot };
        let raw_full = mul(&Xform { pos: want_pos, rot: want_rot }, &eff_rel.inverse());
        if !is_finite_xform(&raw_full) {
            return None;
        }
        if weight < 1.0 {
            xf_lerp(&ns[last], &raw_full, weight)
        } else {
            raw_full
        }
    };
    st.raw = Some(raw);
    // Smoothing (SmoothDamp, ω = 2 / SmoothTime).
    let prev_valid = st.smoothed.filter(is_finite_xform);
    if !is_finite_vec3(st.vel) {
        st.vel = Vec3::ZERO;
    }
    let goal = match (prev_valid, smooth_time > 1e-6 && dt > 0.0) {
        (Some(prev), true) => {
            let omega = 2.0 / smooth_time;
            let x = omega * dt;
            let e = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
            let change = prev.pos - raw.pos;
            let temp = (st.vel + change * omega) * dt;
            let next_vel = (st.vel - temp * omega) * e;
            let pos = raw.pos + (change + temp) * e;
            let rot = rot_lerp(prev.rot, raw.rot, (1.0 - e * (1.0 + x)).clamp(0.0, 1.0));
            if is_finite_vec3(pos) && is_finite_vec3(next_vel) {
                st.vel = next_vel;
                Xform { pos, rot }
            } else {
                st.vel = Vec3::ZERO;
                raw
            }
        }
        _ => {
            st.vel = Vec3::ZERO;
            raw
        }
    };
    st.smoothed = Some(goal);
    let pole = pole_point(d, ik);
    match kind {
        // LookAt: point effector's LookVector (-Z) at smoothed target `goal.pos`.
        3 => {
            let n = links.len();
            for i in 0..n {
                let p0w = p0_world(&base, &links, i);
                let mut node_l = links.clone();
                let (_, ns) = nodes_from(&p0w, &mut node_l[i..]);
                let ew = mul(&ns[ns.len() - 1], &eff_rel);
                let look = -(ew.rot * Vec3::Z);
                let want = (goal.pos - ew.pos).normalize_or_zero();
                if want == Vec3::ZERO {
                    break;
                }
                let full = safe_rotation_arc(look, want);
                let share = 1.0 / (n - i) as f32;
                turn(&mut links, i, Quat::IDENTITY.slerp(full, share), &p0w);
                clamp_link(&mut links[i], limits[i]);
            }
            return Some(
                links
                    .iter()
                    .zip(&links0)
                    .map(|(l, o)| {
                        let blended = xf_lerp(&o.t, &l.t, weight);
                        let safe = if is_finite_xform(&blended) { blended } else { o.t };
                        (l.motor, safe)
                    })
                    .collect(),
            );
        }
        _ => {
            if kind != 2 && links.len() >= 2 {
                // Bones between the nodes; iterate more when constraints restrict motion.
                let iters = if has_limits { 10 } else { 4 };
                let eff_goal_pos = mul(&goal, &eff_rel).pos;
                for _ in 0..iters {
                    let (_, cur) = nodes_from(&base, &mut links.clone());
                    let goal_pos = if kind == 1 {
                        let ew = mul(&cur[last], &eff_rel);
                        let at = Xform { pos: eff_goal_pos, rot: ew.rot };
                        mul(&at, &eff_rel.inverse()).pos
                    } else {
                        goal.pos
                    };
                    let mut pts: Vec<Vec3> = cur.iter().map(|n| n.pos).collect();
                    fabrik(&mut pts, goal_pos, pole);
                    for i in 0..last {
                        let (_, cur) = nodes_from(&base, &mut links.clone());
                        let a = (cur[i + 1].pos - cur[i].pos).normalize_or_zero();
                        let b = (pts[i + 1] - cur[i].pos).normalize_or_zero();
                        if a == Vec3::ZERO || b == Vec3::ZERO {
                            continue;
                        }
                        let p0w = p0_world(&base, &links, i);
                        turn(&mut links, i, safe_rotation_arc(a, b), &p0w);
                        clamp_link(&mut links[i], limits[i]);
                    }
                }
            }
            if kind == 0 || kind == 2 {
                // The end joint takes the target's rotation.
                let p0w = p0_world(&base, &links, last);
                let l = &mut links[last];
                let node = mul(&mul(&p0w, &l.c0), &l.t);
                let want = Xform { pos: node.pos, rot: goal.rot };
                let next = mul(&mul(&p0w, &l.c0).inverse(), &want);
                if is_finite_xform(&next) {
                    l.t = Xform { pos: next.pos, rot: ortho(next.rot) };
                }
                clamp_link(l, limits[last]);
            }
        }
    }
    Some(
        links
            .iter()
            .zip(&links0)
            .map(|(l, o)| {
                let safe = if is_finite_xform(&l.t) { l.t } else { o.t };
                (l.motor, safe)
            })
            .collect(),
    )
}

/// Nodes of a chain from its base part's world frame.
fn nodes_from(base: &Xform, links: &mut [Link]) -> (Xform, Vec<Xform>) {
    let mut out = Vec::with_capacity(links.len());
    let mut p0 = *base;
    for l in links.iter() {
        let n = mul(&mul(&p0, &l.c0), &l.t);
        out.push(n);
        p0 = mul(&n, &l.c1.inverse());
    }
    (*base, out)
}

// --------------------------------------------------------- Animator Root Motion

/// Per-frame root motion delta extracted from an animated root joint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RootMotionDelta {
    /// Root translation delta in the previous root joint's local space.
    pub translation: Vec3,
    /// Root rotation delta (unit quaternion, positive-w hemisphere).
    pub rotation: Quat,
}

impl RootMotionDelta {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    /// Converts this delta into a rigid `Xform` (matching `Animator.RootMotion`).
    pub fn to_xform(&self) -> Xform {
        let pos = if is_finite_vec3(self.translation) { self.translation } else { Vec3::ZERO };
        let q = if self.rotation.is_finite() && self.rotation.length_squared() > 1e-12 {
            self.rotation.normalize()
        } else {
            Quat::IDENTITY
        };
        Xform { pos, rot: Mat3::from_quat(q) }
    }

    /// Returns true if both translation and rotation contain only finite numbers.
    pub fn is_finite(&self) -> bool {
        is_finite_vec3(self.translation) && self.rotation.is_finite()
    }

    /// Extracts the yaw rotation component (radians around Y, YXZ order).
    pub fn yaw(&self) -> f32 {
        if !self.rotation.is_finite() || self.rotation.length_squared() <= 1e-12 {
            return 0.0;
        }
        let (y, _, _) = self.rotation.normalize().to_euler(EulerRot::YXZ);
        if y.is_finite() { y } else { 0.0 }
    }
}

impl Default for RootMotionDelta {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Returns whether root motion extraction is enabled on an `Animator`.
pub fn is_root_motion_enabled(d: &Document, animator: Ref) -> bool {
    if animator.is_none() || !d.exists(animator) {
        return false;
    }
    if let Some(Variant::Bool(on)) = d.prop(animator, "RootMotionEnabled") {
        return on;
    }
    if let Some(Variant::Bool(on)) = d.prop(animator, "RootMotion") {
        return on;
    }
    if let Some(w) = rostudio_render::scene::f32_of(d.prop(animator, "RootMotionWeight")) {
        return w.is_finite() && w > 0.0;
    }
    false
}

/// Resolves the effective root motion blend weight (`0.0..=1.0`) for an `Animator`.
pub fn root_motion_weight(d: &Document, animator: Ref) -> f32 {
    if !is_root_motion_enabled(d, animator) {
        return 0.0;
    }
    match rostudio_render::scene::f32_of(d.prop(animator, "RootMotionWeight")) {
        Some(w) if w.is_finite() && w > 0.0 => w.clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// Finds the rig container (`Model` or root `BasePart`) owned by an `Animator`.
fn animator_rig(d: &Document, animator: Ref) -> Option<Ref> {
    let parent = d.dom.get_by_ref(animator)?.parent();
    if parent.is_none() || !d.exists(parent) {
        return None;
    }
    let rig = match d.class_of(parent).as_deref() {
        Some("Humanoid") | Some("AnimationController") => d.dom.get_by_ref(parent)?.parent(),
        _ => parent,
    };
    if rig.is_none() || !d.exists(rig) {
        return None;
    }
    if d.class_of(rig).is_some_and(|c| c == "Workspace" || c == "DataModel") {
        return None;
    }
    Some(rig)
}

/// Finds the animated root joint (`Motor6D` / `AnimationConstraint` driving
/// `HumanoidRootPart` -> `LowerTorso`/`Torso`, or a skinned `Root` /
/// `HumanoidRootPart` / `LowerTorso` `Bone`) for an `Animator`.
pub fn find_root_joint(d: &Document, animator: Ref) -> Option<Ref> {
    let rig = animator_rig(d, animator)?;
    let mut fallback_joint: Option<Ref> = None;
    let mut best_bone: Option<(u8, Ref)> = None;

    for inst in d.dom.descendants_of(rig) {
        let r = inst.referent();
        if crate::rig::is_animated_joint(&inst.class) {
            if matches!(d.prop(r, "Enabled"), Some(Variant::Bool(false))) {
                continue;
            }
            if let Some((p0, p1, _, _)) = rostudio_core::body::joint_frames(d, r) {
                let n0 = d.dom.get_by_ref(p0).map(|x| x.name.as_str()).unwrap_or("");
                let n1 = d.dom.get_by_ref(p1).map(|x| x.name.as_str()).unwrap_or("");
                if n0 == "HumanoidRootPart" && (n1 == "LowerTorso" || n1 == "Torso") {
                    return Some(r);
                }
                if fallback_joint.is_none()
                    && (n1 == "HumanoidRootPart"
                        || n1 == "LowerTorso"
                        || inst.name == "Root"
                        || inst.name == "RootJoint")
                {
                    fallback_joint = Some(r);
                }
            }
        } else if inst.class == "Bone" {
            let parent_name = d.dom.get_by_ref(inst.parent()).map(|x| x.name.as_str()).unwrap_or("");
            let parent_is_part = is_a(d, inst.parent(), "BasePart");
            let rank = if inst.name == "Root" {
                0
            } else if inst.name == "HumanoidRootPart" {
                1
            } else if inst.name == "LowerTorso" {
                2
            } else if parent_is_part && (parent_name == "HumanoidRootPart" || parent_name == "LowerTorso") {
                3
            } else {
                continue;
            };
            if best_bone.is_none_or(|(best, _)| rank < best) {
                best_bone = Some((rank, r));
            }
        }
    }
    fallback_joint.or_else(|| best_bone.map(|(_, r)| r))
}

/// Extracts per-frame root motion delta (`Vec3` translation + `Quat` rotation)
/// between two root joint transforms (`prev` -> `curr`), clamping runaway
/// translations and sanitizing any non-finite values to identity.
pub fn extract_root_motion_delta(prev: &Xform, curr: &Xform) -> RootMotionDelta {
    if !is_finite_xform(prev) || !is_finite_xform(curr) {
        return RootMotionDelta::IDENTITY;
    }
    let q_prev = safe_quat_from_mat3(prev.rot);
    let q_curr = safe_quat_from_mat3(curr.rot);
    let raw_diff = curr.pos - prev.pos;
    if !is_finite_vec3(raw_diff) {
        return RootMotionDelta::IDENTITY;
    }
    let r_prev_t = Mat3::from_quat(q_prev).transpose();
    let mut translation = r_prev_t * raw_diff;
    if !is_finite_vec3(translation) {
        translation = Vec3::ZERO;
    } else {
        let len = translation.length();
        if !len.is_finite() {
            translation = Vec3::ZERO;
        } else if len > MAX_ROOT_MOTION_TRANSLATION {
            translation = translation.normalize_or_zero() * MAX_ROOT_MOTION_TRANSLATION;
        }
    }
    let mut rotation = q_prev.conjugate() * q_curr;
    if !rotation.is_finite() || rotation.length_squared() <= 1e-12 {
        rotation = Quat::IDENTITY;
    } else {
        rotation = rotation.normalize();
        if rotation.w < 0.0 {
            rotation = -rotation;
        }
    }
    RootMotionDelta { translation, rotation }
}

/// Extracts root motion delta for an `Animator` between two root joint transforms,
/// returning `RootMotionDelta::IDENTITY` when `RootMotion` is disabled or no
/// root joint exists.
pub fn extract_animator_root_motion(
    d: &Document,
    animator: Ref,
    prev: &Xform,
    curr: &Xform,
) -> RootMotionDelta {
    if !is_root_motion_enabled(d, animator) || find_root_joint(d, animator).is_none() {
        return RootMotionDelta::IDENTITY;
    }
    extract_root_motion_delta(prev, curr)
}

/// IKControl getters (Studio's numbers in edit mode too).
pub fn getter(lua: &Lua, d: &Document, ik: Ref, st: Option<&IkState>, name: &str, index: i64) -> mlua::Result<Value> {
    let cfv = |x: Xform| -> mlua::Result<Value> {
        mlua::IntoLua::into_lua(crate::ltypes::LCFrame(x), lua)
    };
    match name {
        "GetRawFinalTarget" => return cfv(st.and_then(|s| s.raw).unwrap_or_else(ident)),
        "GetSmoothedFinalTarget" => return cfv(st.and_then(|s| s.smoothed).unwrap_or_else(ident)),
        _ => {}
    }
    let Some((scope, links, _, _)) = chain(d, ik) else {
        return match name {
            "GetChainCount" => Ok(Value::Integer(0)),
            "GetChainLength" => Ok(Value::Number(0.0)),
            _ => cfv(ident()),
        };
    };
    let (base, ns) = nodes(d, scope, &links);
    let count = ns.len().saturating_sub(1);
    match name {
        "GetChainCount" => Ok(Value::Integer(mlua::Integer::try_from(count).unwrap_or(mlua::Integer::MAX))),
        "GetChainLength" => Ok(Value::Number(
            ns.windows(2).map(|w| (w[1].pos - w[0].pos).length() as f64).sum(),
        )),
        "GetNodeWorldCFrame" | "GetNodeLocalCFrame" => {
            if index < 1 || index as usize > ns.len() {
                return cfv(ident());
            }
            let i = index as usize - 1;
            if name == "GetNodeWorldCFrame" {
                cfv(ns[i])
            } else {
                let parent = if i == 0 { base } else { ns[i - 1] };
                cfv(mul(&parent.inverse(), &ns[i]))
            }
        }
        _ => Ok(Value::Nil),
    }
}

/// Every IKControl in a document, by Priority (lowest first).
pub fn controls(d: &Document) -> Vec<Ref> {
    let all: Vec<Ref> = d
        .dom
        .descendants_of(d.dom.root_ref())
        .filter(|i| i.class == "IKControl")
        .map(|i| i.referent())
        .collect();
    by_priority(d, &all)
}

/// IKControls in solving order: by Priority, ties in the given order.
pub fn by_priority(d: &Document, iks: &[Ref]) -> Vec<Ref> {
    let mut v: Vec<(i32, Ref)> = iks
        .iter()
        .map(|r| {
            let p = num(d, *r, "Priority", 0.0);
            (if p.is_finite() { p as i32 } else { 0 }, *r)
        })
        .collect();
    v.sort_by_key(|(p, _)| *p);
    v.into_iter().map(|(_, r)| r).collect()
}

pub fn to_variant(x: &Xform) -> Variant {
    Variant::CFrame(CFrame::from(x.to_cframe()))
}

#[allow(dead_code)]
pub fn hashmap() -> HashMap<Ref, IkState> {
    HashMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::types::Enum;
    use rbx_dom_weak::InstanceBuilder;

    fn pos_xf(x: f32, y: f32, z: f32) -> Xform {
        Xform { pos: Vec3::new(x, y, z), rot: Mat3::IDENTITY }
    }

    fn apply_transforms(d: &mut Document, solved: &[(Ref, Xform)]) {
        let key = rbx_dom_weak::ustr("Transform");
        for &(r, xf) in solved {
            if let Some(inst) = d.dom.get_by_ref_mut(r) {
                inst.properties.insert(key, to_variant(&xf));
            }
        }
    }

    #[test]
    fn ik_motor6d_chain_converges_and_zero_weight_is_noop() {
        let mut d = Document::new_place();
        let ws = d.workspace().unwrap();
        let model = d.dom.insert(ws, InstanceBuilder::new("Model").with_name("ArmRig"));

        let base = d.dom.insert(
            model,
            InstanceBuilder::new("Part")
                .with_name("Base")
                .with_property("CFrame", to_variant(&pos_xf(0.0, 0.0, 0.0))),
        );
        let upper = d.dom.insert(
            model,
            InstanceBuilder::new("Part")
                .with_name("Upper")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -0.5, 0.0))),
        );
        let lower = d.dom.insert(
            model,
            InstanceBuilder::new("Part")
                .with_name("Lower")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -1.5, 0.0))),
        );
        let hand = d.dom.insert(
            model,
            InstanceBuilder::new("Part")
                .with_name("Hand")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -2.0, 0.0))),
        );

        d.dom.insert(
            upper,
            InstanceBuilder::new("Motor6D")
                .with_name("Shoulder")
                .with_property("Part0", Variant::Ref(base))
                .with_property("Part1", Variant::Ref(upper))
                .with_property("C0", to_variant(&pos_xf(0.0, 0.0, 0.0)))
                .with_property("C1", to_variant(&pos_xf(0.0, 0.5, 0.0))),
        );
        d.dom.insert(
            lower,
            InstanceBuilder::new("Motor6D")
                .with_name("Elbow")
                .with_property("Part0", Variant::Ref(upper))
                .with_property("Part1", Variant::Ref(lower))
                .with_property("C0", to_variant(&pos_xf(0.0, -0.5, 0.0)))
                .with_property("C1", to_variant(&pos_xf(0.0, 0.5, 0.0))),
        );
        d.dom.insert(
            hand,
            InstanceBuilder::new("Motor6D")
                .with_name("Wrist")
                .with_property("Part0", Variant::Ref(lower))
                .with_property("Part1", Variant::Ref(hand))
                .with_property("C0", to_variant(&pos_xf(0.0, -0.5, 0.0)))
                .with_property("C1", to_variant(&pos_xf(0.0, 0.0, 0.0))),
        );

        let target_pos = Vec3::new(1.0, -1.0, 0.5);
        let tgt = d.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("Target")
                .with_property("CFrame", to_variant(&pos_xf(target_pos.x, target_pos.y, target_pos.z))),
        );
        let ik = d.dom.insert(
            model,
            InstanceBuilder::new("IKControl")
                .with_property("ChainRoot", Variant::Ref(upper))
                .with_property("EndEffector", Variant::Ref(hand))
                .with_property("Target", Variant::Ref(tgt))
                .with_property("Type", Variant::Enum(Enum::from_u32(1))) // Position
                .with_property("SmoothTime", Variant::Float32(0.0))
                .with_property("Weight", Variant::Float32(0.0)),
        );

        // Weight = 0.0 must be a clean no-op.
        let mut st = IkState::default();
        assert!(solve(&d, ik, &mut st, 1.0 / 60.0).is_none());

        // Weight = 1.0 converges toward target position.
        d.dom
            .get_by_ref_mut(ik)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("Weight"), Variant::Float32(1.0));
        let solved = solve(&d, ik, &mut st, 1.0 / 60.0).expect("ik solve");
        assert_eq!(solved.len(), 3);
        apply_transforms(&mut d, &solved);

        let (scope, links, _, _) = chain(&d, ik).unwrap();
        let (_, ns) = nodes(&d, scope, &links);
        let dist = (ns[2].pos - target_pos).length();
        assert!(dist < 0.02, "expected hand node near target, dist={dist}");
    }

    #[test]
    fn ik_skinned_bone_chain_converges_and_zero_weight_is_noop() {
        let mut d = Document::new_place();
        let ws = d.workspace().unwrap();
        let mesh = d.dom.insert(
            ws,
            InstanceBuilder::new("MeshPart")
                .with_name("SkinnedArm")
                .with_property("CFrame", to_variant(&pos_xf(0.0, 0.0, 0.0))),
        );
        let bone1 = d.dom.insert(
            mesh,
            InstanceBuilder::new("Bone")
                .with_name("UpperBone")
                .with_property("CFrame", to_variant(&pos_xf(0.0, 0.0, 0.0))),
        );
        let bone2 = d.dom.insert(
            bone1,
            InstanceBuilder::new("Bone")
                .with_name("LowerBone")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -1.0, 0.0))),
        );
        let bone3 = d.dom.insert(
            bone2,
            InstanceBuilder::new("Bone")
                .with_name("HandBone")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -1.0, 0.0))),
        );

        let target_pos = Vec3::new(0.8, -1.2, 0.4);
        let tgt = d.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("Target")
                .with_property("CFrame", to_variant(&pos_xf(target_pos.x, target_pos.y, target_pos.z))),
        );
        let pole = d.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("Pole")
                .with_property("CFrame", to_variant(&pos_xf(0.0, -1.0, 2.0))),
        );
        let ik = d.dom.insert(
            mesh,
            InstanceBuilder::new("IKControl")
                .with_property("ChainRoot", Variant::Ref(bone1))
                .with_property("EndEffector", Variant::Ref(bone3))
                .with_property("Target", Variant::Ref(tgt))
                .with_property("Pole", Variant::Ref(pole))
                .with_property("Type", Variant::Enum(Enum::from_u32(1))) // Position
                .with_property("SmoothTime", Variant::Float32(0.0))
                .with_property("Weight", Variant::Float32(0.0)),
        );

        let (_, links, _, _) = chain(&d, ik).expect("bone chain");
        assert_eq!(links.len(), 3);

        // Weight = 0.0 is a no-op.
        let mut st = IkState::default();
        assert!(solve(&d, ik, &mut st, 1.0 / 60.0).is_none());

        // Weight = 1.0 converges Bone3's TransformedWorldCFrame to target.
        d.dom
            .get_by_ref_mut(ik)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("Weight"), Variant::Float32(1.0));
        let solved = solve(&d, ik, &mut st, 1.0 / 60.0).expect("bone ik solve");
        assert_eq!(solved.len(), 3);
        for &(_, xf) in &solved {
            assert!(is_finite_xform(&xf));
        }
        apply_transforms(&mut d, &solved);

        let hand_world = rostudio_core::attachment::world(&d, bone3, true).unwrap();
        let dist = (hand_world.pos - target_pos).length();
        assert!(dist < 0.02, "expected HandBone near target, dist={dist}");
    }

    #[test]
    fn ik_degenerate_chain_and_nan_inputs_never_produce_nan() {
        let mut d = Document::new_place();
        let ws = d.workspace().unwrap();
        let mesh = d.dom.insert(
            ws,
            InstanceBuilder::new("MeshPart")
                .with_name("DegenerateRig")
                .with_property("CFrame", to_variant(&pos_xf(0.0, 0.0, 0.0))),
        );
        // Zero-length (coincident) 3-bone chain.
        let b1 = d.dom.insert(
            mesh,
            InstanceBuilder::new("Bone")
                .with_name("B1")
                .with_property("CFrame", to_variant(&ident())),
        );
        let b2 = d.dom.insert(
            b1,
            InstanceBuilder::new("Bone")
                .with_name("B2")
                .with_property("CFrame", to_variant(&ident())),
        );
        let b3 = d.dom.insert(
            b2,
            InstanceBuilder::new("Bone")
                .with_name("B3")
                .with_property("CFrame", to_variant(&ident())),
        );
        let tgt = d.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("Target")
                .with_property("CFrame", to_variant(&pos_xf(2.0, 1.0, -1.0))),
        );
        let nan_pole = d.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("NaNPole")
                .with_property("CFrame", to_variant(&pos_xf(f32::NAN, f32::INFINITY, 0.0))),
        );
        let ik = d.dom.insert(
            mesh,
            InstanceBuilder::new("IKControl")
                .with_property("ChainRoot", Variant::Ref(b1))
                .with_property("EndEffector", Variant::Ref(b3))
                .with_property("Target", Variant::Ref(tgt))
                .with_property("Pole", Variant::Ref(nan_pole))
                .with_property("SmoothTime", Variant::Float32(f32::NAN))
                .with_property("Weight", Variant::Float32(1.0)),
        );

        let mut st = IkState::default();
        // All four IKControlType values (Transform, Position, Rotation, LookAt) on a zero-length chain.
        for kind in 0..=3u32 {
            d.dom
                .get_by_ref_mut(ik)
                .unwrap()
                .properties
                .insert(rbx_dom_weak::ustr("Type"), Variant::Enum(Enum::from_u32(kind)));
            let solved = solve(&d, ik, &mut st, f32::NAN).expect("degenerate chain finite output");
            for &(_, xf) in &solved {
                assert!(is_finite_xform(&xf), "non-finite output for kind={kind}: {xf:?}");
            }
        }

        // NaN target must return None without panicking or corrupting transforms.
        d.dom
            .get_by_ref_mut(tgt)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("CFrame"), to_variant(&pos_xf(f32::NAN, 0.0, 0.0)));
        assert!(solve(&d, ik, &mut st, 1.0 / 60.0).is_none());

        // Infinite target must also return None.
        d.dom
            .get_by_ref_mut(tgt)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("CFrame"), to_variant(&pos_xf(0.0, f32::INFINITY, 0.0)));
        assert!(solve(&d, ik, &mut st, 1.0 / 60.0).is_none());

        // NaN weight must return None.
        d.dom
            .get_by_ref_mut(tgt)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("CFrame"), to_variant(&pos_xf(1.0, 0.0, 0.0)));
        d.dom
            .get_by_ref_mut(ik)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("Weight"), Variant::Float32(f32::NAN));
        assert!(solve(&d, ik, &mut st, 1.0 / 60.0).is_none());
    }

    #[test]
    fn animator_root_motion_delta_extraction_between_keyframes() {
        // Pure delta between two keyframes (translation + 45-degree yaw).
        let yaw_rad = std::f32::consts::FRAC_PI_4;
        let kf0 = Xform {
            pos: Vec3::new(1.0, 0.0, 2.0),
            rot: Mat3::IDENTITY,
        };
        let kf1 = Xform {
            pos: Vec3::new(1.0, 0.5, -1.0),
            rot: Mat3::from_rotation_y(yaw_rad),
        };
        let delta = extract_root_motion_delta(&kf0, &kf1);
        assert!(delta.is_finite());
        assert!((delta.translation - Vec3::new(0.0, 0.5, -3.0)).length() < 1e-5);
        assert!((delta.yaw() - yaw_rad).abs() < 1e-4);

        // Non-finite inputs sanitize to identity.
        let nan_kf = Xform { pos: Vec3::new(f32::NAN, 0.0, 0.0), rot: Mat3::IDENTITY };
        assert_eq!(extract_root_motion_delta(&kf0, &nan_kf), RootMotionDelta::IDENTITY);
        assert_eq!(extract_root_motion_delta(&nan_kf, &kf1), RootMotionDelta::IDENTITY);

        // Runaway / overflow translation is sanitized/clamped.
        let huge_kf = Xform { pos: Vec3::new(5000.0, 0.0, 0.0), rot: Mat3::IDENTITY };
        let clamped = extract_root_motion_delta(&ident(), &huge_kf);
        assert!(clamped.is_finite());
        assert!((clamped.translation.length() - MAX_ROOT_MOTION_TRANSLATION).abs() < 1e-3);

        // Rig integration: R15 Motor6D (HumanoidRootPart -> LowerTorso) + RootMotionEnabled toggle.
        let mut d = Document::new_place();
        let ws = d.workspace().unwrap();
        let model = d.dom.insert(ws, InstanceBuilder::new("Model").with_name("Char"));
        let hrp = d.dom.insert(model, InstanceBuilder::new("Part").with_name("HumanoidRootPart"));
        let lt = d.dom.insert(model, InstanceBuilder::new("Part").with_name("LowerTorso"));
        let root_motor = d.dom.insert(
            lt,
            InstanceBuilder::new("Motor6D")
                .with_name("Root")
                .with_property("Part0", Variant::Ref(hrp))
                .with_property("Part1", Variant::Ref(lt)),
        );
        let hum = d.dom.insert(model, InstanceBuilder::new("Humanoid"));
        let animator = d.dom.insert(hum, InstanceBuilder::new("Animator"));

        assert_eq!(find_root_joint(&d, animator), Some(root_motor));
        // Disabled by default -> returns IDENTITY.
        assert_eq!(extract_animator_root_motion(&d, animator, &kf0, &kf1), RootMotionDelta::IDENTITY);

        // Enable RootMotion -> extracts exact delta.
        d.dom
            .get_by_ref_mut(animator)
            .unwrap()
            .properties
            .insert(rbx_dom_weak::ustr("RootMotionEnabled"), Variant::Bool(true));
        let extracted = extract_animator_root_motion(&d, animator, &kf0, &kf1);
        assert!((extracted.translation - Vec3::new(0.0, 0.5, -3.0)).length() < 1e-5);
        assert!((extracted.yaw() - yaw_rad).abs() < 1e-4);

        // Skinned Root Bone rig also resolves cleanly.
        let sk_model = d.dom.insert(ws, InstanceBuilder::new("Model").with_name("SkinnedChar"));
        let sk_mesh = d.dom.insert(sk_model, InstanceBuilder::new("MeshPart").with_name("Body"));
        let root_bone = d.dom.insert(sk_mesh, InstanceBuilder::new("Bone").with_name("Root"));
        let ac = d.dom.insert(sk_model, InstanceBuilder::new("AnimationController"));
        let sk_anim = d.dom.insert(
            ac,
            InstanceBuilder::new("Animator")
                .with_property("RootMotionEnabled", Variant::Bool(true)),
        );
        assert_eq!(find_root_joint(&d, sk_anim), Some(root_bone));
        let sk_delta = extract_animator_root_motion(&d, sk_anim, &kf0, &kf1);
        assert!((sk_delta.translation - Vec3::new(0.0, 0.5, -3.0)).length() < 1e-5);
    }
}
