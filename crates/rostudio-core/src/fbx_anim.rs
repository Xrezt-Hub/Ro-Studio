//! FBX animation reading for `Plugin:ImportFbxAnimation` (binary FBX 7.x,
//! the files fbx.rs reads), as Studio 0.747 imports it. Every rule below was
//! measured in Studio with the files checks/plugins/services/fixtures/
//! fbxanim/variants.py writes (captures/fbxanim-studio.txt; driver
//! studio_fbxanim.py, probe probes/SvcM_fbxanim_measure.lua) and a real
//! third-party walk cycle (1612 poses, not in the repo); plugin_host/
//! api_fbx_anim.rs builds the KeyframeSequence from what this returns.
//!
//! - The file: binary FBX only (ASCII, text, a file without Definitions or
//!   an AnimationStack: "Import failed").
//! - The take: the file's first AnimationStack. Its time range is the
//!   Takes entry of the stack's name (LocalTime) when there is one, else the
//!   stack's LocalStart / LocalStop (GlobalSettings TimeSpan is not used).
//! - Frames: the TimeMode's rate (TimeMode 6: 30 fps, 11: 24, 9: 29.97;
//!   14, custom: CustomFrameRate, 12.5 when it is below 1 or missing);
//!   `round(length / period) + 1` frames with the period a float (7.5 fps
//!   makes 7 a second, 12.5 makes 13), sampled every 1 / rate seconds from
//!   the range start but given Times spread evenly over the range in
//!   floats (k × length / n): 7.5 fps over 1 s samples 0.9333 s as Time 1.
//! - Layers: every unmuted layer of the stack, in order. The base layer's
//!   curve node gives a channel's value (its curves, else its d|X/Y/Z; 0 when
//!   only later layers animate the channel, scale too); each later layer
//!   then blends in by its BlendMode and Weight: translation additive
//!   (+ w × value), override (w × value) or passthrough (a weighted mix),
//!   a root node's later-layer translations turned 180° about Y (x, z
//!   negated); scale × value^w (multiply), + w × value
//!   (ScaleAccumulationMode additive), value^w (override) or geometric
//!   (passthrough); rotations as matrices in XYZ, base × slerp(I, layer, w)
//!   (additive), the layer whatever the weight (override) or slerp(base,
//!   layer, w) (passthrough), with the angles negated before and after for a
//!   node whose RotationOrder parity is odd (XZY, YXZ, ZYX), the order
//!   counting for that when RotationActive is set or the node has a parent
//!   Model; RotationAccumulationMode by channel adds the angles. The base
//!   layer's Weight and every Solo change nothing; a muted base layer is no
//!   motion. Measured with checks/plugins/services/fixtures/fbxanim/lab.py
//!   (lab_*, lab2_*, lab3: isolated axes, orders, weights and modes).
//! - Nodes: a Model with curves on Lcl Translation / Rotation / Scaling in
//!   any layer and a NodeAttribute (DefaultAttributeIndex set: without it a
//!   node never is a Pose). With isR15 (the default) only skeleton nodes (a
//!   Skeleton attribute); without it any. Nodes left out hang their
//!   children on the nearest kept ancestor: one with a NodeAttribute (a
//!   Null with isR15) adds no motion, one without moves with its curves and
//!   rests at its static transform (Lcl Rotation included). Nothing is
//!   matched to the rig and names are kept ("mixamorig:Hips" stays). A file
//!   without any NodeAttribute gives one Pose named after the file.
//! - A node's transform: Lcl Translation (or its curves); rotation only
//!   from curves (an axis without a curve takes the curve node's d|X/Y/Z;
//!   a node with no rotation curve node has none: the static Lcl Rotation
//!   never counts); PreRotation, PostRotation and RotationOrder only with
//!   RotationActive; RotationPivot / RotationOffset / ScalingPivot /
//!   ScalingOffset always (FBX: T Roff Rp Rpre R Rpost⁻¹ Rp⁻¹ Soff Sp S
//!   Sp⁻¹; pivots.fbx); scaling scales the offsets of the node's
//!   descendants per axis (no shear) and nothing else, a zero in it making
//!   the node's rotation and its children's Poses NaN as in Studio. The
//!   BindPose is not read: a node's rest is that transform with no rotation
//!   and its static scaling.
//! - Units and axes: file units are studs (UnitScaleFactor and UpAxis are
//!   not applied); a Pose is the node's change from its rest in its own
//!   frame, turned 180° about Y (x, z negated).
//! - With isR15, a node named exactly "Root" is renamed HumanoidRootPart,
//!   and its children's changes are taken in the file's frame (its motion
//!   moves to them); a top-level HumanoidRootPart's Pose is its animated
//!   transform (rest not taken off) times the 180° turn.

use std::collections::HashMap;

use glam::{DMat3, DMat4, DVec3};

use crate::fbx::{self, Node, Prop};

/// FBX time units per second.
pub const KTIME: i64 = 46_186_158_000;

/// Studio's error for every file it can't import.
pub const IMPORT_FAILED: &str = "Import failed";

/// A rigid transform (rotation, position in studs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Xf {
    pub rot: DMat3,
    pub pos: DVec3,
}

impl Xf {
    pub const IDENTITY: Xf = Xf { rot: DMat3::IDENTITY, pos: DVec3::ZERO };

    fn mul(self, o: Xf) -> Xf {
        Xf { rot: self.rot * o.rot, pos: self.pos + self.rot * o.pos }
    }

    fn inverse(self) -> Xf {
        let r = self.rot.transpose();
        Xf { rot: r, pos: -(r * self.pos) }
    }
}

/// One kept node: its Pose name, its parent among the kept nodes, and its
/// Pose CFrame at each frame.
#[derive(Debug, Clone)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    pub poses: Vec<Xf>,
}

#[derive(Debug, Clone)]
pub struct Clip {
    /// The animation stack's name.
    pub name: String,
    /// Keyframe times (seconds from the range start).
    pub times: Vec<f64>,
    /// Kept nodes in file order (a parent before its children).
    pub bones: Vec<Bone>,
    /// The rest height of the file's "LowerTorso" node (file units), if it
    /// has a NodeAttribute: Studio writes `-height - 1` into the R15
    /// AnimationRigData.
    pub lower_torso_height: Option<f64>,
    /// No node of the file has a NodeAttribute (none has a
    /// DefaultAttributeIndex): Studio makes one Pose named after the file
    /// (the 180° turn at every frame) and a one-node AnimationRigData.
    pub file_root: bool,
}

#[derive(Debug, Clone)]
struct Curve {
    times: Vec<i64>,
    values: Vec<f64>,
    /// Per key: (flags, right slope, next-left slope).
    attrs: Vec<(i64, f64, f64)>,
}

const INTERP_CONSTANT: i64 = 0x2;
const INTERP_LINEAR: i64 = 0x4;
const INTERP_CUBIC: i64 = 0x8;
const CONSTANT_NEXT: i64 = 0x100;

impl Curve {
    fn read(n: &Node) -> Option<Curve> {
        let ints = |name: &str| match n.child(name).and_then(|c| c.props.first()) {
            Some(Prop::Ints(v)) => v.clone(),
            Some(p) => p.as_i64().into_iter().collect(),
            None => Vec::new(),
        };
        let floats = |name: &str| match n.child(name).and_then(|c| c.props.first()) {
            Some(Prop::Floats(v)) => v.clone(),
            Some(p) => p.as_f64().into_iter().collect(),
            None => Vec::new(),
        };
        let times = ints("KeyTime");
        let values = floats("KeyValueFloat");
        if times.is_empty() || times.len() != values.len() {
            return None;
        }
        let flags = ints("KeyAttrFlags");
        let data = floats("KeyAttrDataFloat");
        let counts = ints("KeyAttrRefCount");
        let mut attrs = Vec::with_capacity(times.len());
        for (j, &count) in counts.iter().enumerate() {
            let space_left = times.len().saturating_sub(attrs.len());
            if space_left == 0 {
                break;
            }
            let flag = flags.get(j).copied().unwrap_or(INTERP_LINEAR);
            let r_slope = data.get(j * 4).copied().unwrap_or(0.0);
            let next_l_slope = data.get(j * 4 + 1).copied().unwrap_or(0.0);
            let repeat = if count <= 0 {
                0
            } else {
                usize::try_from(count).map_or(space_left, |n| n.min(space_left))
            };
            attrs.resize(attrs.len() + repeat, (flag, r_slope, next_l_slope));
        }
        // Files that leave the attribute runs out: linear keys.
        let last = attrs.last().copied().unwrap_or((INTERP_LINEAR, 0.0, 0.0));
        attrs.resize(times.len(), last);
        Some(Curve { times, values, attrs })
    }

    /// The curve's value at `t` (ticks, file time): before the first key
    /// its value, after the last the last.
    fn at(&self, t: i64) -> f64 {
        let n = self.times.len();
        if t <= self.times[0] {
            return self.values[0];
        }
        for i in 0..n - 1 {
            let (t0, t1) = (self.times[i], self.times[i + 1]);
            if t < t1 {
                let (v0, v1) = (self.values[i], self.values[i + 1]);
                if t1 <= t0 {
                    return v0;
                }
                let f = self.attrs[i].0;
                let u = (t - t0) as f64 / (t1 - t0) as f64;
                if f & INTERP_CONSTANT != 0 {
                    return if f & CONSTANT_NEXT != 0 { v1 } else { v0 };
                }
                if f & INTERP_CUBIC != 0 {
                    return hermite(v0, self.attrs[i].1, v1, self.attrs[i].2, seconds(t1 - t0), u);
                }
                return v0 + (v1 - v0) * u;
            }
        }
        self.values[n - 1]
    }
}

pub fn seconds(tick: i64) -> f64 {
    tick as f64 / KTIME as f64
}

/// Cubic Hermite between two keys `dt` seconds apart, slopes per second.
pub fn hermite(v0: f64, s0: f64, v1: f64, s1: f64, dt: f64, u: f64) -> f64 {
    let (u2, u3) = (u * u, u * u * u);
    (2.0 * u3 - 3.0 * u2 + 1.0) * v0 + (u3 - 2.0 * u2 + u) * dt * s0 + (-2.0 * u3 + 3.0 * u2) * v1 + (u3 - u2) * dt * s1
}

/// Frames per second of an FBX GlobalSettings TimeMode (FbxTime::EMode).
fn frame_rate(mode: i64, custom: f64) -> f64 {
    match mode {
        1 => 120.0,
        2 => 100.0,
        3 => 60.0,
        4 => 50.0,
        5 => 48.0,
        6 | 7 => 30.0,
        8 | 9 => 29.97,
        10 => 25.0,
        11 => 24.0,
        12 => 1000.0,
        13 => 23.976,
        // A custom rate below 1 (or none): 12.5 (measured: 0, 0.6, 0.99,
        // -5 and a missing CustomFrameRate all give 12.5).
        14 if custom >= 1.0 => custom,
        14 => 12.5,
        15 => 96.0,
        16 => 72.0,
        17 => 59.94,
        18 => 119.88,
        _ => 30.0,
    }
}

fn obj_name(n: &Node) -> String {
    let raw = n.props.get(1).and_then(|p| p.as_str()).unwrap_or_default();
    let s = raw.split(|b| *b == 0).next().unwrap_or_default();
    String::from_utf8_lossy(s).into_owned()
}

fn ktime(p: &HashMap<String, Vec<Prop>>, name: &str) -> Option<i64> {
    p.get(name).and_then(|v| v.first()?.as_i64())
}

/// One curve node of a Model: its layer, channel (0 T, 1 R, 2 S), the
/// d|X/Y/Z values and the axis curves.
struct Channel {
    layer: usize,
    kind: usize,
    defaults: [Option<f64>; 3],
    axes: [Option<Curve>; 3],
}

impl Channel {
    /// The curve node's value at `tick`: an axis's curve, else its d|X/Y/Z,
    /// else `fill`.
    fn at(&self, tick: i64, fill: f64) -> DVec3 {
        let mut v = DVec3::splat(fill);
        for a in 0..3 {
            if let Some(x) = self.axes[a].as_ref().map(|k| k.at(tick)).or(self.defaults[a]) {
                v[a] = x;
            }
        }
        v
    }

    /// Samples each XYZ component at `tick`, falling back to `rest_vec` when
    /// an axis has neither a curve nor a channel default.
    fn sample_with_rest(&self, tick: i64, rest_vec: DVec3) -> DVec3 {
        DVec3::new(
            self.axes[0].as_ref().map(|c| c.at(tick)).or(self.defaults[0]).unwrap_or(rest_vec.x),
            self.axes[1].as_ref().map(|c| c.at(tick)).or(self.defaults[1]).unwrap_or(rest_vec.y),
            self.axes[2].as_ref().map(|c| c.at(tick)).or(self.defaults[2]).unwrap_or(rest_vec.z),
        )
    }
}

/// An AnimationLayer's blending properties (FbxAnimLayer's).
#[derive(Debug, Clone, Copy)]
struct Layer {
    /// Weight / 100.
    weight: f64,
    /// BlendMode: 0 additive, 1 override, 2 override passthrough.
    mode: i64,
    /// RotationAccumulationMode 1: by channel (Euler angles add).
    by_channel: bool,
    /// ScaleAccumulationMode 1: additive (else multiply).
    scale_add: bool,
    mute: bool,
}

impl Layer {
    fn read(n: Option<&Node>) -> Layer {
        let p = n.map(|n| n.props70()).unwrap_or_default();
        let num = |k: &str| p.get(k).and_then(|v| v.first()?.as_f64());
        let int = |k: &str| p.get(k).and_then(|v| v.first()?.as_i64()).unwrap_or(0);
        Layer {
            weight: num("Weight").unwrap_or(100.0) / 100.0,
            mode: int("BlendMode"),
            by_channel: int("RotationAccumulationMode") == 1,
            scale_add: int("ScaleAccumulationMode") == 1,
            mute: int("Mute") != 0,
        }
    }
}

struct Model {
    name: String,
    props: HashMap<String, Vec<Prop>>,
    parent: Option<usize>,
    /// The node has a NodeAttribute (DefaultAttributeIndex set): without
    /// one it is never a Pose.
    attr: bool,
    skeleton: bool,
    chans: Vec<Channel>,
}

/// XYZ Euler angles (degrees) of a rotation matrix (FBX XYZ: X first).
fn euler_xyz(m: DMat3) -> DVec3 {
    let r = m.transpose().to_cols_array_2d(); // r[row][col]
    let y = (-r[2][0]).clamp(-1.0, 1.0).asin();
    let (x, z) = if r[2][0].abs() < 1.0 - 1e-12 {
        (r[2][1].atan2(r[2][2]), r[1][0].atan2(r[0][0]))
    } else {
        ((-r[1][2]).atan2(r[1][1]), 0.0)
    };
    DVec3::new(x, y, z) * (180.0 / std::f64::consts::PI)
}

fn rot_xyz(d: DVec3) -> DMat3 {
    DMat3::from_mat4(fbx::euler_ordered(d, 0))
}

/// From `a` to `b` by `w` along the shortest arc.
fn slerp(a: DMat3, b: DMat3, w: f64) -> DMat3 {
    let (qa, mut qb) = (glam::DQuat::from_mat3(&a), glam::DQuat::from_mat3(&b));
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    DMat3::from_quat(qa.slerp(qb, w).normalize())
}

impl Model {
    fn active(&self) -> bool {
        self.props.get("RotationActive").and_then(|v| v.first()?.as_i64()).unwrap_or(0) != 0
    }

    fn order(&self) -> i64 {
        self.props.get("RotationOrder").and_then(|v| v.first()?.as_i64()).unwrap_or(0)
    }

    fn vec(&self, k: &str, d: DVec3) -> DVec3 {
        fbx::vec3_prop(&self.props, k, d)
    }

    /// The channel's value blended over the layers (None: no layer animates
    /// it). Measured in Studio (captures/fbxanim-studio.txt, lab* cases):
    /// the base layer's curve node (its curves, else its d|X/Y/Z; nothing
    /// when it has none: 0, also for scale) then each later unmuted layer
    /// in turn, additive (+ weight × value; scale × value^weight, or
    /// + weight × value with ScaleAccumulationMode additive), override
    /// (weight × value; scale value^weight) or passthrough (a weighted
    /// mix; scale geometric). A root node's later-layer translations are
    /// turned 180° about Y (x, z negated). The base layer's Weight and
    /// Solo change nothing; a muted base layer counts as no motion
    /// (scale 1).
    fn blend(&self, kind: usize, tick: i64, layers: &[Layer], root: bool) -> Option<DVec3> {
        let live = |c: &&Channel| c.kind == kind && !layers[c.layer].mute;
        if !self.chans.iter().any(|c| live(&c)) {
            return None;
        }
        let one = if kind == 2 { 1.0 } else { 0.0 };
        let mut v = if layers[0].mute {
            DVec3::splat(one)
        } else {
            self.chans.iter().find(|c| c.kind == kind && c.layer == 0).map(|c| c.at(tick, 0.0)).unwrap_or(DVec3::ZERO)
        };
        for c in self.chans.iter().filter(|c| live(c) && c.layer > 0) {
            let ly = layers[c.layer];
            let w = ly.weight;
            let mut l = c.at(tick, one);
            if kind == 0 && root {
                l = DVec3::new(-l.x, l.y, -l.z);
            }
            v = match (kind, ly.mode) {
                (2, 1) => l.powf(w),
                (2, 2) => v.powf(1.0 - w) * l.powf(w),
                (2, _) if ly.scale_add => v + l * w,
                (2, _) => v * l.powf(w),
                (_, 1) => l * w,
                (_, 2) => v * (1.0 - w) + l * w,
                _ => v + l * w,
            };
        }
        Some(v)
    }

    /// The node's rotation curves blended over the layers, as Euler angles
    /// in the node's order (measured): a later layer combines with the
    /// result so far as rotations (XYZ matrices base × layer; for a node
    /// whose RotationOrder parity is odd (XZY, YXZ, ZYX) the angles are
    /// negated before and after, which is base × layer in that order's
    /// sense), additive by slerp from identity by the weight, override
    /// replacing it whatever the weight, passthrough slerping by the
    /// weight; with RotationAccumulationMode by channel the angles add.
    /// The order counts for the parity when RotationActive is set or the
    /// node has a parent Model (an inactive root composes in XYZ).
    fn rotation(&self, tick: i64, layers: &[Layer], parity_order: i64) -> DVec3 {
        let live = |c: &&Channel| c.kind == 1 && !layers[c.layer].mute;
        let mut e = if layers[0].mute {
            DVec3::ZERO
        } else {
            self.chans.iter().find(|c| c.kind == 1 && c.layer == 0).map(|c| c.at(tick, 0.0)).unwrap_or(DVec3::ZERO)
        };
        let sign = if matches!(parity_order, 1 | 3 | 5) { -1.0 } else { 1.0 };
        for c in self.chans.iter().filter(|c| live(c) && c.layer > 0) {
            let ly = layers[c.layer];
            let l = c.at(tick, 0.0);
            if ly.by_channel {
                e = match ly.mode {
                    1 => l * ly.weight,
                    2 => e * (1.0 - ly.weight) + l * ly.weight,
                    _ => e + l * ly.weight,
                };
                continue;
            }
            let (x, lm) = (rot_xyz(e * sign), rot_xyz(l * sign));
            let m = match ly.mode {
                1 => lm,
                2 => slerp(x, lm, ly.weight),
                _ => x * slerp(DMat3::IDENTITY, lm, ly.weight),
            };
            e = euler_xyz(m) * sign;
        }
        e
    }

    /// (translation, rotation, scale) at `tick`, or at rest (`None`). The
    /// translation is the local offset with the node's rotation / scaling
    /// pivots and offsets (FBX: T Roff Rp Rpre R Rpost⁻¹ Rp⁻¹ Soff Sp S
    /// Sp⁻¹, pivots and offsets with or without RotationActive; measured
    /// with pivots.fbx), before the ancestors' scale.
    ///
    /// `kept`: the node is a Pose. Measured (rest_* cases): a node that is
    /// no Pose but has a NodeAttribute (a Null with isR15) doesn't move
    /// (its static transform at every frame); one without a NodeAttribute
    /// moves with its curves and rests at its static transform, Lcl
    /// Rotation included (a Pose's rest leaves the Lcl Rotation out).
    fn trs(&self, tick: Option<i64>, layers: &[Layer], root: bool, kept: bool) -> (DVec3, DMat3, DVec3) {
        let static_t = self.vec("Lcl Translation", DVec3::ZERO);
        let static_s = self.vec("Lcl Scaling", DVec3::ONE);
        let static_r = if kept { DVec3::ZERO } else { self.vec("Lcl Rotation", DVec3::ZERO) };
        let tick = if !kept && self.attr { None } else { tick };
        let (t, r, s) = match tick {
            None => (static_t, static_r, static_s),
            Some(tick) => {
                let po = if self.active() || !root { self.order() } else { 0 };
                let has_r = self.chans.iter().any(|c| c.kind == 1 && !layers[c.layer].mute);
                (
                    self.blend(0, tick, layers, root).unwrap_or(static_t),
                    if has_r { self.rotation(tick, layers, po) } else { static_r },
                    self.blend(2, tick, layers, root).unwrap_or(static_s),
                )
            }
        };
        let (pre, post, order) = if self.active() {
            (self.vec("PreRotation", DVec3::ZERO), self.vec("PostRotation", DVec3::ZERO), self.order())
        } else {
            (DVec3::ZERO, DVec3::ZERO, 0)
        };
        let m3 = |d: DVec3, o: i64| DMat3::from_mat4(fbx::euler_ordered(d, o));
        let rot = m3(pre, 0) * m3(r, order) * m3(post, 0).transpose();
        let (rp, roff) = (self.vec("RotationPivot", DVec3::ZERO), self.vec("RotationOffset", DVec3::ZERO));
        let (sp, soff) = (self.vec("ScalingPivot", DVec3::ZERO), self.vec("ScalingOffset", DVec3::ZERO));
        (t + roff + rp + rot * (-rp + soff + sp - s * sp), rot, s)
    }
}

/// The 180° turn about Y between the file's frame and Roblox's.
fn turn(x: Xf) -> Xf {
    let f = DMat3::from_diagonal(DVec3::new(-1.0, 1.0, -1.0));
    Xf { rot: f * x.rot * f, pos: f * x.pos }
}

/// Reads the file's animation for ImportFbxAnimation(rig, isR15).
pub fn read(bytes: &[u8], r15: bool) -> Result<Clip, String> {
    let fail = || IMPORT_FAILED.to_string();
    let (_, top) = fbx::parse(bytes).map_err(|_| fail())?;
    let find = |name: &str| top.iter().find(|n| n.name == name);
    let objects = find("Objects").ok_or_else(fail)?;
    if find("Definitions").is_none() {
        return Err(fail());
    }
    let gs = find("GlobalSettings").map(|g| g.props70()).unwrap_or_default();
    let fps = frame_rate(
        gs.get("TimeMode").and_then(|v| v.first()?.as_i64()).unwrap_or(0),
        gs.get("CustomFrameRate").and_then(|v| v.first()?.as_f64()).unwrap_or(0.0),
    );

    let mut by_id: HashMap<i64, &Node> = HashMap::new();
    for o in &objects.kids {
        if let Some(id) = o.props.first().and_then(|p| p.as_i64()) {
            by_id.insert(id, o);
        }
    }
    let mut links: Vec<(i64, i64, Option<String>)> = Vec::new();
    if let Some(c) = find("Connections") {
        for l in c.children("C") {
            let (Some(a), Some(b)) = (l.props.get(1).and_then(|p| p.as_i64()), l.props.get(2).and_then(|p| p.as_i64())) else {
                continue;
            };
            let prop = l.props.get(3).and_then(|p| p.as_str()).map(|s| String::from_utf8_lossy(s).into_owned());
            links.push((a, b, prop));
        }
    }
    let class = |id: i64| by_id.get(&id).map(|n| n.name.as_str()).unwrap_or("");

    let stack = objects.kids.iter().find(|n| n.name == "AnimationStack").ok_or_else(fail)?;
    let stack_id = stack.props.first().and_then(|p| p.as_i64()).ok_or_else(fail)?;
    let stack_name = obj_name(stack);
    let layers: Vec<i64> =
        links.iter().filter(|(a, b, p)| *b == stack_id && p.is_none() && class(*a) == "AnimationLayer").map(|l| l.0).collect();
    let mut blend: Vec<Layer> = layers.iter().map(|id| Layer::read(by_id.get(id).copied())).collect();
    if blend.is_empty() {
        blend.push(Layer::read(None));
    }

    // Models in file order.
    let model_nodes: Vec<&Node> = objects.kids.iter().filter(|n| n.name == "Model").collect();
    let index: HashMap<i64, usize> =
        model_nodes.iter().enumerate().filter_map(|(i, n)| Some((n.props.first()?.as_i64()?, i))).collect();
    let mut models: Vec<Model> = model_nodes
        .iter()
        .map(|n| Model { name: obj_name(n), props: n.props70(), parent: None, attr: false, skeleton: false, chans: Vec::new() })
        .collect();
    for (a, b, p) in &links {
        let (Some(&ai), None) = (index.get(a), p) else { continue };
        if let Some(&bi) = index.get(b) {
            models[ai].parent = Some(bi);
        }
    }
    for (a, b, p) in &links {
        if p.is_some() || class(*a) != "NodeAttribute" {
            continue;
        }
        let Some(&bi) = index.get(b) else { continue };
        let skeleton = by_id[a].child("TypeFlags").and_then(|t| t.props.first()?.as_str()).is_some_and(|s| s == b"Skeleton");
        // The FBX SDK gives a node no attribute unless DefaultAttributeIndex says which.
        let indexed = models[bi].props.get("DefaultAttributeIndex").and_then(|v| v.first()?.as_i64()).is_some_and(|i| i >= 0);
        models[bi].skeleton |= skeleton && indexed;
        models[bi].attr |= indexed;
    }
    for (li, layer) in layers.iter().enumerate() {
        for (cn, l, _) in &links {
            if l != layer || class(*cn) != "AnimationCurveNode" {
                continue;
            }
            for (c2, m, prop) in &links {
                let (true, Some(prop), Some(&mi)) = (c2 == cn, prop.as_deref(), index.get(m)) else { continue };
                let kind = match prop {
                    "Lcl Translation" => 0,
                    "Lcl Rotation" => 1,
                    "Lcl Scaling" => 2,
                    _ => continue,
                };
                let cnp = by_id[cn].props70();
                let d = |k: &str| cnp.get(k).and_then(|v| v.first()?.as_f64());
                let mut ch = Channel { layer: li, kind, defaults: [d("d|X"), d("d|Y"), d("d|Z")], axes: [None, None, None] };
                for (c3, n3, pa) in &links {
                    if n3 != cn || class(*c3) != "AnimationCurve" {
                        continue;
                    }
                    let axis = match pa.as_deref() {
                        Some("d|X") => 0,
                        Some("d|Y") => 1,
                        Some("d|Z") => 2,
                        _ => continue,
                    };
                    ch.axes[axis] = Curve::read(by_id[c3]);
                }
                if ch.axes.iter().any(Option::is_some) {
                    models[mi].chans.push(ch);
                }
            }
        }
    }

    // The time range: the take of the stack's name, else the stack's own.
    let take = find("Takes").and_then(|t| {
        t.children("Take").find(|k| k.props.first().and_then(|p| p.as_str()).is_some_and(|s| s == stack_name.as_bytes()))
    });
    let take_range = take.and_then(|k| {
        let lt = k.child("LocalTime")?;
        Some((lt.props.first()?.as_i64()?, lt.props.get(1)?.as_i64()?))
    });
    let sp = stack.props70();
    let (start, stop) = match take_range {
        Some(r) => r,
        None => {
            let times = models.iter().flat_map(|m| &m.chans).flat_map(|c| c.axes.iter().flatten()).flat_map(|c| c.times.iter().copied());
            let (lo, hi) = times.fold((i64::MAX, i64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
            let start = ktime(&sp, "LocalStart").unwrap_or(if lo == i64::MAX { 0 } else { lo });
            (start, ktime(&sp, "LocalStop").unwrap_or(hi.max(start)))
        }
    };
    // round(length / period) + 1 frames with the period a float (1 / 7.5 s
    // gives 7 a second, 1 / 12.5 s 13), sampled every 1 / rate seconds from
    // the start, their Times spread evenly over the range (measured: 7.5
    // fps over 1 s samples 0, 0.1333 .. 0.9333 s as Times 0, 1/7 .. 1;
    // 30 fps over 1.04 s samples k/30 as Times k × 1.04/31).
    let frames = build_sample_timeline(start, stop, fps);

    // Kept nodes, their kept parents and Pose names.
    let keep: Vec<bool> = models.iter().map(|m| !m.chans.is_empty() && if r15 { m.skeleton } else { m.attr }).collect();
    let kept: Vec<usize> = (0..models.len()).filter(|&i| keep[i]).collect();
    let slot: HashMap<usize, usize> = kept.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    let kept_parent = |mut i: usize| {
        let mut guard = 0;
        while let Some(p) = models[i].parent {
            if keep[p] {
                return Some(p);
            }
            i = p;
            guard += 1;
            if guard > 4096 {
                break;
            }
        }
        None
    };
    let renamed: Vec<bool> = kept.iter().map(|&i| r15 && models[i].name == "Root").collect();

    // World transforms: offsets scale with the ancestors' scale (per axis),
    // rotations don't. Also the node's own world scale (a zero in it: Studio
    // gives NaN rotations).
    let world_s = |i: usize, tick: Option<i64>| {
        let mut chain = vec![i];
        let mut c = i;
        while let Some(p) = models[c].parent {
            if chain.len() > 4096 {
                break;
            }
            chain.push(p);
            c = p;
        }
        let (mut pos, mut rot, mut sacc) = (DVec3::ZERO, DMat3::IDENTITY, DVec3::ONE);
        for &m in chain.iter().rev() {
            let (t, r, s) = models[m].trs(tick, &blend, models[m].parent.is_none(), keep[m]);
            pos += rot * (sacc * t);
            rot *= r;
            sacc *= s;
        }
        (Xf { rot, pos }, sacc)
    };
    let world = |i: usize, tick: Option<i64>| world_s(i, tick).0;
    let rest: Vec<Xf> = kept.iter().map(|&i| world(i, None)).collect();
    let mut bones: Vec<Bone> = kept
        .iter()
        .enumerate()
        .map(|(k, &i)| Bone {
            name: if renamed[k] { "HumanoidRootPart".into() } else { models[i].name.clone() },
            parent: kept_parent(i).map(|p| slot[&p]),
            poses: Vec::with_capacity(frames.len()),
        })
        .collect();
    for &(tick, _) in &frames {
        let now_s: Vec<(Xf, DVec3)> = kept.iter().map(|&i| world_s(i, Some(tick))).collect();
        let now: Vec<Xf> = now_s.iter().map(|n| n.0).collect();
        let flat = |s: DVec3| s.x == 0.0 || s.y == 0.0 || s.z == 0.0;
        for k in 0..kept.len() {
            let (la, lr) = match bones[k].parent {
                Some(p) => {
                    let frame = if renamed[p] { Xf::IDENTITY } else { now[p] };
                    (frame.inverse().mul(now[k]), rest[p].inverse().mul(rest[k]))
                }
                None => (now[k], rest[k]),
            };
            let pose = if r15 && bones[k].parent.is_none() && bones[k].name == "HumanoidRootPart" {
                Xf { rot: la.rot * DMat3::from_diagonal(DVec3::new(-1.0, 1.0, -1.0)), pos: la.pos }
            } else {
                turn(lr.inverse().mul(la))
            };
            // A zero world scale: Studio's rotation of the node is NaN, and
            // all of its children's poses (measured: lab_def sp / sc).
            let nan = DMat3::from_cols_array(&[f64::NAN; 9]);
            let pose = match bones[k].parent {
                Some(p) if flat(now_s[p].1) => Xf { rot: nan, pos: DVec3::splat(f64::NAN) },
                _ if flat(now_s[k].1) => Xf { rot: nan, ..pose },
                _ => pose,
            };
            bones[k].poses.push(pose);
        }
    }
    let lower_torso_height = models.iter().position(|m| m.name == "LowerTorso" && m.attr).map(|i| world(i, None).pos.y);
    let file_root = !models.iter().any(|m| m.attr);
    Ok(Clip { name: stack_name, times: frames.iter().map(|f| f.1).collect(), bones, lower_torso_height, file_root })
}

/// Safety ceiling on sampled animation frames (20 minutes at 30 fps).
const FRAME_COUNT_CAP: i64 = 36_000;

/// Builds `(fbx_tick, seconds)` sample timestamps evenly across `[start, stop]`
/// at `fps`, clamping frame count to prevent runaway allocations.
fn build_sample_timeline(start: i64, stop: i64, fps: f64) -> Vec<(i64, f64)> {
    let span_ticks = stop.saturating_sub(start).max(0);
    let duration_secs = span_ticks as f64 / KTIME as f64;
    let step_secs = (1.0 / fps) as f32 as f64;
    let est_steps = (duration_secs / step_secs).round();
    let count = if est_steps.is_finite() && est_steps > 0.0 {
        (est_steps as i64).min(FRAME_COUNT_CAP)
    } else {
        0
    };
    let duration_f32 = duration_secs as f32;
    let ticks_per_frame = KTIME as f64 / fps;
    (0..=count)
        .map(|idx| {
            let t_sec = if count == 0 {
                0.0
            } else {
                (idx as f32 * duration_f32 / count as f32) as f64
            };
            let tick = start.saturating_add((idx as f64 * ticks_per_frame).round() as i64);
            (tick, t_sec)
        })
        .collect()
}

/// Animated bone track for skinned `Bone` rigs, storing rest-local CFrame and
/// per-frame right-multiplied `Bone.Transform` deltas (`rest_local^-1 * anim_local`).
#[derive(Debug, Clone)]
pub struct SkinnedBone {
    pub name: String,
    pub parent: Option<usize>,
    /// Local rest transform relative to `parent` (or mesh world if root), in studs.
    pub rest_local: Xf,
    /// Per-frame `Bone.Transform` delta: `rest_local.inverse() * anim_local`.
    pub poses: Vec<Xf>,
}

#[derive(Debug, Clone)]
pub struct SkinnedClip {
    pub name: String,
    pub times: Vec<f64>,
    pub bones: Vec<SkinnedBone>,
}

/// Projects a 4x4 affine transform onto a right-handed rigid transform (orthonormal
/// rotation via Gram-Schmidt + translation), ignoring shear or non-uniform scale.
fn extract_rigid_xf(mat: DMat4) -> Xf {
    let tr = mat.w_axis.truncate();
    let pos = if tr.is_finite() { tr } else { DVec3::ZERO };
    let ux = mat.x_axis.truncate().normalize_or_zero();
    let y_col = mat.y_axis.truncate();
    let uy = (y_col - ux * y_col.dot(ux)).normalize_or_zero();
    let rot = if ux.length_squared() > 1e-6 && uy.length_squared() > 1e-6 {
        let uz = ux.cross(uy);
        let basis = DMat3::from_cols(ux, uy, uz);
        if basis.is_finite() { basis } else { DMat3::IDENTITY }
    } else {
        DMat3::IDENTITY
    };
    Xf { rot, pos }
}

/// Converts FBX global coordinate convention (`UnitScaleFactor`, `UpAxis`, `UpAxisSign`)
/// into Roblox's Y-up stud coordinate frame.
fn global_settings_to_roblox(gs: &HashMap<String, Vec<Prop>>) -> (f64, DMat4) {
    let fps = frame_rate(
        gs.get("TimeMode").and_then(|v| v.first()?.as_i64()).unwrap_or(0),
        gs.get("CustomFrameRate").and_then(|v| v.first()?.as_f64()).unwrap_or(0.0),
    );
    let cm_scale = gs
        .get("UnitScaleFactor")
        .and_then(|v| v.first()?.as_f64())
        .unwrap_or(1.0);
    let up_axis = gs.get("UpAxis").and_then(|v| v.first()?.as_i64()).unwrap_or(1);
    let up_sign = gs.get("UpAxisSign").and_then(|v| v.first()?.as_i64()).unwrap_or(1);
    let align_up = match (up_axis, up_sign) {
        (2, s) if s >= 0 => DMat4::from_rotation_x(-std::f64::consts::FRAC_PI_2),
        (2, _) => DMat4::from_rotation_x(std::f64::consts::FRAC_PI_2),
        (0, s) if s >= 0 => DMat4::from_rotation_z(std::f64::consts::FRAC_PI_2),
        (0, _) => DMat4::from_rotation_z(-std::f64::consts::FRAC_PI_2),
        (1, s) if s < 0 => DMat4::from_rotation_z(std::f64::consts::PI),
        _ => DMat4::IDENTITY,
    };
    let to_roblox = DMat4::from_rotation_y(std::f64::consts::PI)
        * align_up
        * DMat4::from_scale(DVec3::splat(cm_scale / 100.0));
    (fps, to_roblox)
}

impl Model {
    fn eval_trs_channel(&self, kind: usize, tick: i64, layers: &[Layer], rest: DVec3) -> Option<DVec3> {
        let is_active = |c: &Channel| c.kind == kind && !layers[c.layer].mute;
        if !self.chans.iter().any(is_active) {
            return None;
        }
        let identity_val = if kind == 2 { 1.0 } else { 0.0 };
        let mut acc = if layers[0].mute {
            rest
        } else {
            self.chans
                .iter()
                .find(|c| c.kind == kind && c.layer == 0)
                .map(|c| c.sample_with_rest(tick, rest))
                .unwrap_or(rest)
        };
        for chan in self.chans.iter().filter(|c| is_active(c) && c.layer > 0) {
            let layer = layers[chan.layer];
            let w = layer.weight;
            let sample = chan.at(tick, identity_val);
            acc = match (kind, layer.mode) {
                (2, 1) => sample.powf(w),
                (2, 2) => acc.powf(1.0 - w) * sample.powf(w),
                (2, _) if layer.scale_add => acc + sample * w,
                (2, _) => acc * sample.powf(w),
                (_, 1) => sample * w,
                (_, 2) => acc * (1.0 - w) + sample * w,
                _ => acc + sample * w,
            };
        }
        Some(acc)
    }

    fn eval_rotation_channel(&self, tick: i64, layers: &[Layer], rot_order: i64, rest_deg: DVec3) -> DVec3 {
        let mut cur = if layers[0].mute {
            rest_deg
        } else {
            self.chans
                .iter()
                .find(|c| c.kind == 1 && c.layer == 0)
                .map(|c| c.sample_with_rest(tick, rest_deg))
                .unwrap_or(rest_deg)
        };
        let handedness = if matches!(rot_order, 1 | 3 | 5) { -1.0 } else { 1.0 };
        for chan in self.chans.iter().filter(|c| c.kind == 1 && c.layer > 0 && !layers[c.layer].mute) {
            let layer = layers[chan.layer];
            let sample = chan.at(tick, 0.0);
            if layer.by_channel {
                cur = match layer.mode {
                    1 => sample * layer.weight,
                    2 => cur * (1.0 - layer.weight) + sample * layer.weight,
                    _ => cur + sample * layer.weight,
                };
            } else {
                let base_m = rot_xyz(cur * handedness);
                let add_m = rot_xyz(sample * handedness);
                let blended = match layer.mode {
                    1 => add_m,
                    2 => slerp(base_m, add_m, layer.weight),
                    _ => base_m * slerp(DMat3::IDENTITY, add_m, layer.weight),
                };
                cur = euler_xyz(blended) * handedness;
            }
        }
        cur
    }

    /// Evaluates the full FBX local affine matrix at `tick` (or static rest pose
    /// when `tick` is `None`), preserving pivots, pre/post rotations, and order.
    fn eval_local_mat4(&self, tick: Option<i64>, layers: &[Layer]) -> DMat4 {
        let rest_t = self.vec("Lcl Translation", DVec3::ZERO);
        let rest_r = self.vec("Lcl Rotation", DVec3::ZERO);
        let rest_s = self.vec("Lcl Scaling", DVec3::ONE);
        let rot_order = if self.active() { self.order() } else { 0 };
        let (tr, rot, scl) = match tick {
            None => (rest_t, rest_r, rest_s),
            Some(tk) => {
                let anim_rot = self.chans.iter().any(|c| c.kind == 1 && !layers[c.layer].mute);
                (
                    self.eval_trs_channel(0, tk, layers, rest_t).unwrap_or(rest_t),
                    if anim_rot {
                        self.eval_rotation_channel(tk, layers, rot_order, rest_r)
                    } else {
                        rest_r
                    },
                    self.eval_trs_channel(2, tk, layers, rest_s).unwrap_or(rest_s),
                )
            }
        };
        let pre = self.vec("PreRotation", DVec3::ZERO);
        let post = self.vec("PostRotation", DVec3::ZERO);
        let r_off = self.vec("RotationOffset", DVec3::ZERO);
        let r_piv = self.vec("RotationPivot", DVec3::ZERO);
        let s_off = self.vec("ScalingOffset", DVec3::ZERO);
        let s_piv = self.vec("ScalingPivot", DVec3::ZERO);
        DMat4::from_translation(tr)
            * DMat4::from_translation(r_off)
            * DMat4::from_translation(r_piv)
            * fbx::euler_ordered(pre, 0)
            * fbx::euler_ordered(rot, rot_order)
            * fbx::euler_ordered(post, 0).inverse()
            * DMat4::from_translation(-r_piv)
            * DMat4::from_translation(s_off)
            * DMat4::from_translation(s_piv)
            * DMat4::from_scale(scl)
            * DMat4::from_translation(-s_piv)
    }
}

/// Topologically orders `selected` model indices so ancestors precede descendants,
/// with cycle protection via 3-state DFS marking.
fn sort_bones_topologically(models: &[Model], selected: &[bool]) -> Vec<usize> {
    fn dfs(idx: usize, models: &[Model], selected: &[bool], state: &mut [u8], order: &mut Vec<usize>) {
        if state[idx] != 0 {
            return;
        }
        state[idx] = 1;
        if let Some(parent) = models[idx].parent {
            if state[parent] == 0 {
                dfs(parent, models, selected, state, order);
            }
        }
        state[idx] = 2;
        if selected[idx] {
            order.push(idx);
        }
    }
    let mut state = vec![0u8; models.len()];
    let mut order = Vec::new();
    for idx in 0..models.len() {
        if selected[idx] {
            dfs(idx, models, selected, &mut state, &mut order);
        }
    }
    order
}

/// Extracts a skinned-bone animation clip from an FBX document, computing
/// `Bone.CFrame` rest poses and `Bone.Transform` local deltas in Roblox stud space.
pub fn read_skinned_bones(bytes: &[u8]) -> Result<SkinnedClip, String> {
    let err = || IMPORT_FAILED.to_string();
    let (_, roots) = fbx::parse(bytes).map_err(|_| err())?;
    let section = |tag: &str| roots.iter().find(|n| n.name == tag);
    let objects = section("Objects").ok_or_else(err)?;
    if section("Definitions").is_none() {
        return Err(err());
    }

    let gs = section("GlobalSettings").map(|g| g.props70()).unwrap_or_default();
    let (fps, to_roblox) = global_settings_to_roblox(&gs);

    let mut nodes_by_id: HashMap<i64, &Node> = HashMap::new();
    for obj in &objects.kids {
        if let Some(id) = obj.props.first().and_then(|p| p.as_i64()) {
            nodes_by_id.insert(id, obj);
        }
    }
    let mut edges: Vec<(i64, i64, Option<String>)> = Vec::new();
    if let Some(conn) = section("Connections") {
        for c in conn.children("C") {
            let (Some(src), Some(dst)) = (
                c.props.get(1).and_then(|p| p.as_i64()),
                c.props.get(2).and_then(|p| p.as_i64()),
            ) else {
                continue;
            };
            let attr = c
                .props
                .get(3)
                .and_then(|p| p.as_str())
                .map(|b| String::from_utf8_lossy(b).into_owned());
            edges.push((src, dst, attr));
        }
    }
    let node_kind = |id: i64| nodes_by_id.get(&id).map(|n| n.name.as_str()).unwrap_or("");

    let stack = objects.kids.iter().find(|n| n.name == "AnimationStack").ok_or_else(err)?;
    let stack_id = stack.props.first().and_then(|p| p.as_i64()).ok_or_else(err)?;
    let clip_name = obj_name(stack);
    let layer_ids: Vec<i64> = edges
        .iter()
        .filter(|(s, d, p)| *d == stack_id && p.is_none() && node_kind(*s) == "AnimationLayer")
        .map(|(s, _, _)| *s)
        .collect();
    let mut layers: Vec<Layer> = layer_ids
        .iter()
        .map(|id| Layer::read(nodes_by_id.get(id).copied()))
        .collect();
    if layers.is_empty() {
        layers.push(Layer::read(None));
    }

    let mut id_to_model: HashMap<i64, usize> = HashMap::new();
    let mut models: Vec<Model> = Vec::new();
    for node in objects.kids.iter().filter(|n| n.name == "Model") {
        let id = node.props.first().and_then(|p| p.as_i64()).unwrap_or(0);
        id_to_model.insert(id, models.len());
        models.push(Model {
            name: obj_name(node),
            props: node.props70(),
            parent: None,
            attr: false,
            skeleton: false,
            chans: Vec::new(),
        });
    }
    for (src, dst, attr) in &edges {
        if attr.is_none() {
            if let (Some(&child_i), Some(&parent_i)) = (id_to_model.get(src), id_to_model.get(dst)) {
                models[child_i].parent = Some(parent_i);
            }
        }
    }

    // Collect bind-pose world matrices from Cluster.TransformLink if present.
    let mut cluster_bind: HashMap<usize, DMat4> = HashMap::new();
    for (src, dst, attr) in &edges {
        if attr.is_some() || node_kind(*dst) != "Deformer" {
            continue;
        }
        let Some(&model_i) = id_to_model.get(src) else { continue };
        let Some(deformer) = nodes_by_id.get(dst) else { continue };
        let is_cluster = deformer
            .props
            .get(2)
            .and_then(|p| p.as_str())
            .is_some_and(|s| s == b"Cluster");
        if !is_cluster {
            continue;
        }
        if let Some(Prop::Floats(vals)) = deformer.child("TransformLink").and_then(|n| n.props.first()) {
            if let Ok(arr) = <[f64; 16]>::try_from(vals.as_slice()) {
                let m = DMat4::from_cols_array(&arr);
                if m.is_finite() {
                    cluster_bind.entry(model_i).or_insert(m);
                }
            }
        }
    }

    // Wire AnimationCurveNode -> Model property channels per layer.
    for (layer_idx, &layer_id) in layer_ids.iter().enumerate() {
        for (cn_id, dst_id, _) in &edges {
            if *dst_id != layer_id || node_kind(*cn_id) != "AnimationCurveNode" {
                continue;
            }
            for (src_id, model_id, prop_name) in &edges {
                let (true, Some(prop_name), Some(&model_i)) =
                    (src_id == cn_id, prop_name.as_deref(), id_to_model.get(model_id))
                else {
                    continue;
                };
                let kind = match prop_name {
                    "Lcl Translation" => 0,
                    "Lcl Rotation" => 1,
                    "Lcl Scaling" => 2,
                    _ => continue,
                };
                let cnp = nodes_by_id[cn_id].props70();
                let def_val = |k: &str| cnp.get(k).and_then(|v| v.first()?.as_f64());
                let mut channel = Channel {
                    layer: layer_idx,
                    kind,
                    defaults: [def_val("d|X"), def_val("d|Y"), def_val("d|Z")],
                    axes: [None, None, None],
                };
                for (curve_id, target_cn, axis_name) in &edges {
                    if target_cn != cn_id || node_kind(*curve_id) != "AnimationCurve" {
                        continue;
                    }
                    let axis = match axis_name.as_deref() {
                        Some("d|X") => 0,
                        Some("d|Y") => 1,
                        Some("d|Z") => 2,
                        _ => continue,
                    };
                    channel.axes[axis] = Curve::read(nodes_by_id[curve_id]);
                }
                if channel.axes.iter().any(Option::is_some) {
                    models[model_i].chans.push(channel);
                }
            }
        }
    }

    // Determine clip time range from Takes, Stack properties, or keyframe bounds.
    let take_bounds = section("Takes")
        .and_then(|takes| {
            takes.children("Take").find(|t| {
                t.props
                    .first()
                    .and_then(|p| p.as_str())
                    .is_some_and(|s| s == clip_name.as_bytes())
            })
        })
        .and_then(|t| {
            let lt = t.child("LocalTime")?;
            Some((lt.props.first()?.as_i64()?, lt.props.get(1)?.as_i64()?))
        });
    let stack_props = stack.props70();
    let (start_tick, stop_tick) = match take_bounds {
        Some(range) => range,
        None => {
            let (min_t, max_t) = models
                .iter()
                .flat_map(|m| &m.chans)
                .flat_map(|c| c.axes.iter().flatten())
                .flat_map(|c| c.times.iter().copied())
                .fold((i64::MAX, i64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
            let lo = ktime(&stack_props, "LocalStart").unwrap_or(if min_t == i64::MAX { 0 } else { min_t });
            let hi = ktime(&stack_props, "LocalStop").unwrap_or(max_t.max(lo));
            (lo, hi)
        }
    };
    let timeline = build_sample_timeline(start_tick, stop_tick, fps);

    let animated: Vec<bool> = models.iter().map(|m| !m.chans.is_empty()).collect();
    let ordered = sort_bones_topologically(&models, &animated);
    if ordered.is_empty() {
        return Err(err());
    }

    let model_to_bone: HashMap<usize, usize> =
        ordered.iter().enumerate().map(|(bone_i, &model_i)| (model_i, bone_i)).collect();

    let nearest_kept_parent = |mut cur: usize| -> Option<usize> {
        for _ in 0..4096 {
            let p = models[cur].parent?;
            if let Some(&bone_i) = model_to_bone.get(&p) {
                return Some(bone_i);
            }
            cur = p;
        }
        None
    };

    let eval_world = |model_i: usize, tick: Option<i64>| -> DMat4 {
        let mut chain = vec![model_i];
        let mut cur = model_i;
        while let Some(p) = models[cur].parent {
            if chain.len() >= 4096 {
                break;
            }
            chain.push(p);
            cur = p;
        }
        chain
            .iter()
            .rev()
            .fold(DMat4::IDENTITY, |acc, &idx| acc * models[idx].eval_local_mat4(tick, &layers))
    };

    let rest_world: Vec<Xf> = ordered
        .iter()
        .map(|&m_idx| {
            let bind_mat = cluster_bind
                .get(&m_idx)
                .copied()
                .unwrap_or_else(|| eval_world(m_idx, None));
            extract_rigid_xf(to_roblox * bind_mat)
        })
        .collect();

    let mut bones: Vec<SkinnedBone> = ordered
        .iter()
        .enumerate()
        .map(|(bone_i, &m_idx)| {
            let parent = nearest_kept_parent(m_idx).filter(|&p| p < bone_i);
            let rest_local = match parent {
                Some(p) => rest_world[p].inverse().mul(rest_world[bone_i]),
                None => rest_world[bone_i],
            };
            SkinnedBone {
                name: models[m_idx].name.clone(),
                parent,
                rest_local,
                poses: Vec::with_capacity(timeline.len()),
            }
        })
        .collect();

    for &(tick, _) in &timeline {
        let frame_world: Vec<Xf> = ordered
            .iter()
            .map(|&m_idx| extract_rigid_xf(to_roblox * eval_world(m_idx, Some(tick))))
            .collect();
        for bone_i in 0..ordered.len() {
            let anim_local = match bones[bone_i].parent {
                Some(p) => frame_world[p].inverse().mul(frame_world[bone_i]),
                None => frame_world[bone_i],
            };
            let delta = bones[bone_i].rest_local.inverse().mul(anim_local);
            bones[bone_i].poses.push(delta);
        }
    }

    Ok(SkinnedClip {
        name: clip_name,
        times: timeline.iter().map(|&(_, t)| t).collect(),
        bones,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAVE: &[u8] = include_bytes!("../../../checks/plugins/services/fixtures/fbxanim/wave.fbx");

    fn pose(c: &Clip, name: &str, frame: usize) -> Xf {
        c.bones.iter().find(|b| b.name == name).unwrap().poses[frame]
    }

    fn close(a: Xf, pos: [f64; 3], rot: [f64; 9]) -> bool {
        let r = a.rot.transpose().to_cols_array(); // row-major
        (a.pos - DVec3::from_array(pos)).length() < 2e-4 && r.iter().zip(rot).all(|(x, y)| (x - y).abs() < 2e-4)
    }

    /// Studio's poses for wave.fbx (captures/fbxanim-studio.txt, `wave`).
    #[test]
    fn wave_matches_studio() {
        let c = read(WAVE, true).unwrap();
        assert_eq!(c.name, "Wave");
        assert_eq!(c.times.len(), 31);
        assert!((c.times[30] - 1.0).abs() < 1e-12);
        let names: Vec<(&str, Option<usize>)> = c.bones.iter().map(|b| (b.name.as_str(), b.parent)).collect();
        assert_eq!(names, [("LowerTorso", None), ("UpperTorso", Some(0)), ("RightUpperArm", Some(1)), ("Antenna", Some(1))]);
        assert!(close(pose(&c, "LowerTorso", 15), [-5.0, 10.0, 0.0], [1., 0., 0., 0., 1., 0., 0., 0., 1.]));
        assert!(close(
            pose(&c, "UpperTorso", 15),
            [0.0; 3],
            [0.852868, 0.040288, 0.520569, -0.150384, 0.973723, 0.171021, -0.5, -0.224144, 0.836516]
        ));
        assert!(close(pose(&c, "Antenna", 15), [0.0; 3], [0.939693, 0.342020, 0., -0.342020, 0.939693, 0., 0., 0., 1.]));
        assert!(close(pose(&c, "RightUpperArm", 30), [0.0; 3], [1., 0., 0., 0., 0., 1., 0., -1., 0.]));
        assert_eq!(c.lower_torso_height, Some(100.0));
        // isR15 false keeps the animated Null too.
        let f = read(WAVE, false).unwrap();
        assert!(close(pose(&f, "Prop", 15), [-25.0, 0.0, 0.0], [1., 0., 0., 0., 1., 0., 0., 0., 1.]));
    }

    #[test]
    fn hermite_uses_slopes_per_second() {
        assert!((hermite(0.0, 0.0, 1.0, 0.0, 1.0, 0.5) - 0.5).abs() < 1e-12);
        assert!((hermite(0.0, 0.0, 1.0, 0.0, 1.0, 0.25) - 0.15625).abs() < 1e-12);
        for u in [0.1, 0.3, 0.7] {
            assert!((hermite(0.0, 1.0, 2.0, 1.0, 2.0, u) - 2.0 * u).abs() < 1e-12);
        }
    }

    #[test]
    fn curve_interpolation_modes() {
        let c = |flags: i64| Curve { times: vec![0, KTIME], values: vec![0.0, 10.0], attrs: vec![(flags, 0.0, 0.0); 2] };
        assert_eq!(c(INTERP_LINEAR).at(KTIME / 4), 2.5);
        assert_eq!(c(INTERP_CONSTANT).at(KTIME / 4), 0.0);
        assert_eq!(c(INTERP_CONSTANT | CONSTANT_NEXT).at(KTIME / 4), 10.0);
        assert!((c(INTERP_CUBIC).at(KTIME / 4) - 1.5625).abs() < 1e-12);
        assert_eq!(c(INTERP_LINEAR).at(-5), 0.0);
        assert_eq!(c(INTERP_LINEAR).at(KTIME * 3), 10.0);
    }

    #[test]
    fn unreadable_files_fail_as_studio() {
        // A mesh-only file has no AnimationStack; not an FBX at all.
        assert_eq!(read(&crate::fbx::sample([100.0, 100.0, 100.0], [0.0, 0.0, 0.0]), true).unwrap_err(), IMPORT_FAILED);
        assert_eq!(read(b"hello", true).unwrap_err(), IMPORT_FAILED);
        assert_eq!(read(b"; FBX 7.4.0 project file\n", false).unwrap_err(), IMPORT_FAILED);
    }

    #[test]
    fn euler_xyz_inverts_rot_xyz() {
        for d in [DVec3::new(30.0, -50.0, 20.0), DVec3::new(-120.0, 40.0, 170.0), DVec3::new(10.0, 89.0, -5.0)] {
            let back = rot_xyz(euler_xyz(rot_xyz(d)));
            assert!(back.abs_diff_eq(rot_xyz(d), 1e-9));
        }
    }

    /// The lab_def capture's layered rotations at t = 1 (Layer2 additive,
    /// weight 1): rxz (base R.x 60, layer R.z 40) is Rx(60)·Rz(40); rord
    /// (RotationActive, ZYX: odd parity) is the layer first, Rz(40)·Rx(30)·Ry(60).
    #[test]
    fn layered_rotation_parity() {
        let m = |b: [f64; 3], l: [f64; 3], order: i64, po: i64| {
            let curve = |v: f64| Curve { times: vec![0], values: vec![v], attrs: vec![(INTERP_LINEAR, 0.0, 0.0)] };
            let chan = |layer: usize, v: [f64; 3]| Channel {
                layer,
                kind: 1,
                defaults: [Some(0.0); 3],
                axes: [Some(curve(v[0])), Some(curve(v[1])), Some(curve(v[2]))],
            };
            let mut props = HashMap::new();
            props.insert("RotationOrder".to_string(), vec![Prop::Int(order)]);
            let model = Model { name: String::new(), props, parent: None, attr: true, skeleton: true, chans: vec![chan(0, b), chan(1, l)] };
            let ly = Layer { weight: 1.0, mode: 0, by_channel: false, scale_add: false, mute: false };
            DMat3::from_mat4(fbx::euler_ordered(model.rotation(0, &[ly, ly], po), order))
        };
        let rx = |a: f64| DMat3::from_rotation_x(a.to_radians());
        let ry = |a: f64| DMat3::from_rotation_y(a.to_radians());
        let rz = |a: f64| DMat3::from_rotation_z(a.to_radians());
        assert!(m([60.0, 0.0, 0.0], [0.0, 0.0, 40.0], 0, 0).abs_diff_eq(rx(60.0) * rz(40.0), 1e-9));
        assert!(m([30.0, 60.0, 0.0], [0.0, 0.0, 40.0], 5, 5).abs_diff_eq(rz(40.0) * rx(30.0) * ry(60.0), 1e-9));
    }

    #[test]
    fn custom_frame_rates() {
        assert_eq!(frame_rate(14, 7.5), 7.5);
        assert_eq!(frame_rate(14, 0.99), 12.5);
        assert_eq!(frame_rate(14, 0.0), 12.5);
        assert_eq!(frame_rate(11, 12.5), 24.0);
    }

    #[test]
    fn rotation_orders_match_fbx() {
        // ZYX (5): Z first, then Y, then X.
        let d = DVec3::new(10.0, 20.0, 30.0) * (std::f64::consts::PI / 180.0);
        let want = glam::DMat4::from_rotation_x(d.x) * glam::DMat4::from_rotation_y(d.y) * glam::DMat4::from_rotation_z(d.z);
        assert!(fbx::euler_ordered(DVec3::new(10.0, 20.0, 30.0), 5).abs_diff_eq(want, 1e-12));
    }
    /// Skinned bone import of wave.fbx applies UnitScaleFactor (0.01 cm→studs),
    /// preserves static rest rotations, and computes exact right-multiplied
    /// `Bone.Transform = rest_local⁻¹ * anim_local` without legacy R15 180° Y turn.
    #[test]
    fn skinned_bones_wave_scales_units_and_reconstructs_world_chain() {
        let sc = read_skinned_bones(WAVE).unwrap();
        assert_eq!(sc.name, "Wave");
        assert_eq!(sc.times.len(), 31);
        // wave.fbx has UnitScaleFactor = 1.0 (cm), so LowerTorso translation of
        // (+5, +10, 0) cm becomes (-0.05, +0.10, 0) studs in Roblox space (after
        // 180° Y to_roblox), and in LowerTorso's own local frame (which is already
        // rotated 180° Y by to_roblox) its delta pos is (+0.05, +0.10, 0) studs!
        let lt = sc.bones.iter().find(|b| b.name == "LowerTorso").unwrap();
        let p15 = lt.poses[15];
        assert!(
            (p15.pos - DVec3::new(0.05, 0.10, 0.0)).length() < 2e-4,
            "expected (+0.05, +0.10, 0) studs, got {:?}",
            p15.pos
        );
        // Reconstructing world transforms via Bone.CFrame * Bone.Transform
        // must produce finite orthonormal rotations for every bone at every frame.
        for f in [0, 15, 30] {
            let mut world: Vec<Xf> = Vec::with_capacity(sc.bones.len());
            for (k, b) in sc.bones.iter().enumerate() {
                let local = b.rest_local.mul(b.poses[f]);
                let w = match b.parent {
                    Some(p) => world[p].mul(local),
                    None => local,
                };
                assert!(w.pos.is_finite() && w.rot.is_finite());
                assert!((w.rot.determinant() - 1.0).abs() < 1e-6);
                world.push(w);
            }
            // LowerTorso world pos at frame 15: rest is (0, 1.0, 0) studs (100 cm),
            // animated is (-0.05, 1.10, 0) studs (after to_roblox 180° Y).
            if f == 15 {
                let lt_idx = sc.bones.iter().position(|b| b.name == "LowerTorso").unwrap();
                assert!(
                    (world[lt_idx].pos - DVec3::new(-0.05, 1.10, 0.0)).length() < 2e-4,
                    "world LowerTorso pos mismatch: {:?}",
                    world[lt_idx].pos
                );
            }
        }
    }

    #[test]
    fn skinned_bones_local_mat4_composes_prerotation_rotation_order_and_partial_curves() {
        // Parent bone has PreRotation = (90, 0, 0), RotationActive = 1, RotationOrder = ZYX (5),
        // static Lcl Rotation = (10, 20, 30), static Lcl Translation = (10, 20, 30),
        // and an animation curve ONLY on Lcl Rotation d|Y (changing from 20° to 65°).
        let mut props = HashMap::new();
        props.insert("RotationActive".to_string(), vec![Prop::Int(1)]);
        props.insert("RotationOrder".to_string(), vec![Prop::Int(5)]);
        props.insert("PreRotation".to_string(), vec![Prop::Float(90.0), Prop::Float(0.0), Prop::Float(0.0)]);
        props.insert("Lcl Rotation".to_string(), vec![Prop::Float(10.0), Prop::Float(20.0), Prop::Float(30.0)]);
        props.insert("Lcl Translation".to_string(), vec![Prop::Float(10.0), Prop::Float(20.0), Prop::Float(30.0)]);
        let y_curve = Curve {
            times: vec![0, KTIME],
            values: vec![20.0, 65.0],
            attrs: vec![(INTERP_LINEAR, 0.0, 0.0); 2],
        };
        let rot_chan = Channel {
            layer: 0,
            kind: 1,
            defaults: [None, Some(20.0), None], // X and Z absent -> must keep static (10, 30)!
            axes: [None, Some(y_curve), None],
        };
        let model = Model {
            name: "Spine".to_string(),
            props,
            parent: None,
            attr: true,
            skeleton: true,
            chans: vec![rot_chan],
        };
        let layers = [Layer { weight: 1.0, mode: 0, by_channel: false, scale_add: false, mute: false }];
        let rest_m = model.eval_local_mat4(None, &layers);
        let anim_m = model.eval_local_mat4(Some(KTIME), &layers);
        let rest_xf = extract_rigid_xf(rest_m);
        let anim_xf = extract_rigid_xf(anim_m);
        let delta = rest_xf.inverse().mul(anim_xf);

        // Expected animated rotation: Pre(90,0,0) * EulerZYX(10, 65, 30).
        let want_rot = DMat3::from_mat4(
            fbx::euler_ordered(DVec3::new(90.0, 0.0, 0.0), 0)
                * fbx::euler_ordered(DVec3::new(10.0, 65.0, 30.0), 5),
        );
        let reconstructed = rest_xf.mul(delta);
        assert!(
            reconstructed.rot.abs_diff_eq(want_rot, 1e-9),
            "PreRotation + ZYX + partial curve mismatch"
        );
        // Translation was NOT animated, so delta pos must be zero and world pos preserved!
        assert!(delta.pos.length() < 1e-9);
        assert!((reconstructed.pos - DVec3::new(10.0, 20.0, 30.0)).length() < 1e-9);
    }
}
