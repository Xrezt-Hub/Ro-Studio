//! Sync between the editor's Document and the edit-mode plugin VM.
//!
//! `take` collects what the editor changed since the last plugin frame
//! (via `Document::marks_for(Reader::Plugins)`), turning tree marks into
//! AncestryChanged / ChildAdded / ChildRemoved / DescendantAdded /
//! DescendantRemoving triples by comparing against the parent map the
//! plugins last saw. `apply` fires those signals on the edit VM.
//!
//! `after_frame` drains the marks left by the plugins' own mutations and
//! keeps the parent map in step with them, so a plugin's own changes don't
//! come back to it as "editor changed this" on the next frame.
//!
//! The selection is compared each frame too: Selection.SelectionChanged
//! fires when the editor's selection differs from the last one plugins saw.

use std::collections::{HashMap, HashSet, VecDeque};

use glam::{Mat3, Vec3};
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::ustr;

use rostudio_core::doc::{self, Document, Mark, Marks, Reader};
use rostudio_core::math::Xform;
use rostudio_engine::runtime::Runtime;

fn is_joint_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Motor6D"
            | "Weld"
            | "WeldConstraint"
            | "Motor"
            | "ManualWeld"
            | "Snap"
            | "Glue"
            | "AnimationConstraint"
    )
}

fn is_joint_link_prop(prop: &str) -> bool {
    matches!(
        prop,
        "Part0" | "Part1" | "Part0Internal" | "Part1Internal" | "Enabled"
    )
}

fn is_joint_pose_prop(prop: &str) -> bool {
    is_joint_link_prop(prop)
        || matches!(prop, "C0" | "C1" | "CFrame0" | "Transform" | "State" | "CurrentAngle")
}

fn compose_xform(lhs: &Xform, rhs: &Xform) -> Xform {
    Xform {
        pos: lhs.apply(rhs.pos),
        rot: lhs.rot * rhs.rot,
    }
}

fn identity_xform() -> Xform {
    Xform {
        pos: Vec3::ZERO,
        rot: Mat3::IDENTITY,
    }
}

fn debug_marks_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ROSTUDIO_PLUGIN_DEBUG_MARKS").is_some())
}

fn is_base_part(doc: &Document, r: Ref) -> bool {
    doc.dom
        .get_by_ref(r)
        .is_some_and(|inst| doc::is_a(&inst.class, "BasePart"))
}

/// Computes the relative offset `Part0^-1 * Part1` for a `WeldConstraint`.
/// Prefers the cached `CFrame0` when active or non-identity, otherwise derives
/// the offset directly from the two parts' current world transforms.
fn weld_constraint_offset(doc: &Document, joint_ref: Ref, p0: Ref, p1: Ref) -> Option<Xform> {
    let inst = doc.dom.get_by_ref(joint_ref)?;
    let stored_cf0 = match inst.properties.get(&ustr("CFrame0")) {
        Some(Variant::CFrame(cf)) => Some(Xform::from_cframe(cf)),
        _ => None,
    };
    let state_active =
        matches!(inst.properties.get(&ustr("State")), Some(Variant::Int32(bits)) if (bits & 2) != 0);
    let ident = identity_xform();
    if state_active {
        return Some(stored_cf0.unwrap_or(ident));
    }
    if let Some(cf) = stored_cf0 {
        let is_ident = cf.pos.length() < 1e-6 && cf.rot.abs_diff_eq(ident.rot, 1e-6);
        if !is_ident {
            return Some(cf);
        }
    }
    let (Some(Variant::CFrame(cf0)), Some(Variant::CFrame(cf1))) =
        (doc.prop(p0, "CFrame"), doc.prop(p1, "CFrame"))
    else {
        return None;
    };
    let xf0 = Xform::from_cframe(&cf0);
    let xf1 = Xform::from_cframe(&cf1);
    Some(compose_xform(&xf0.inverse(), &xf1))
}

#[derive(Clone, Copy)]
struct JointEdge {
    part0: Ref,
    part1: Ref,
    relative: Xform,
}

fn evaluate_joint(doc: &Document, joint_ref: Ref) -> Option<JointEdge> {
    let inst = doc.dom.get_by_ref(joint_ref)?;
    let cls = inst.class.as_str();
    if !is_joint_class(cls) || !rostudio_core::body::joint_enabled(doc, joint_ref) {
        return None;
    }

    if cls == "WeldConstraint" {
        let (part0, part1) = rostudio_core::body::joint_parts(doc, joint_ref)?;
        if part0 == part1 || !is_base_part(doc, part0) || !is_base_part(doc, part1) {
            return None;
        }
        let relative = weld_constraint_offset(doc, joint_ref, part0, part1)?;
        return Some(JointEdge { part0, part1, relative });
    }

    let (part0, part1, c0, c1) = rostudio_core::body::joint_frames_for(doc, inst)?;
    if part0 == part1 || !is_base_part(doc, part0) || !is_base_part(doc, part1) {
        return None;
    }

    let anim_delta = match cls {
        "Motor6D" | "AnimationConstraint" => match doc.prop(joint_ref, "Transform") {
            Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf),
            _ => identity_xform(),
        },
        "Motor" => {
            let angle = match doc.prop(joint_ref, "CurrentAngle") {
                Some(Variant::Float32(a)) => a,
                Some(Variant::Float64(a)) => a as f32,
                _ => 0.0,
            };
            Xform {
                pos: Vec3::ZERO,
                rot: Mat3::from_rotation_z(angle),
            }
        }
        _ => identity_xform(),
    };
    let relative = compose_xform(&compose_xform(&c0, &anim_delta), &c1.inverse());
    Some(JointEdge { part0, part1, relative })
}

/// Cached adjacency table from `Part0` to workspace joints so edit-mode pose
/// updates propagate cleanly without rescanning the entire workspace each frame.
#[derive(Default)]
struct JointIndex {
    ready: bool,
    doc_id: u64,
    workspace_ref: Option<Ref>,
    tree_rev: u64,
    outgoing: HashMap<Ref, Vec<Ref>>,
    all_joints: Vec<Ref>,
}

impl JointIndex {
    fn mark_stale(&mut self) {
        self.ready = false;
    }

    fn refresh(&mut self, doc: &Document) {
        let ws = doc.workspace();
        if self.ready
            && self.doc_id == doc.id
            && self.workspace_ref == ws
            && self.tree_rev == doc.tree_revision
        {
            return;
        }
        self.outgoing.clear();
        self.all_joints.clear();
        if let Some(ws_ref) = ws {
            for inst in doc.dom.descendants_of(ws_ref) {
                let cls = inst.class.as_str();
                if !is_joint_class(cls) {
                    continue;
                }
                let jref = inst.referent();
                self.all_joints.push(jref);
                let endpoints = if cls == "WeldConstraint" {
                    rostudio_core::body::joint_parts(doc, jref)
                } else {
                    rostudio_core::body::joint_frames_for(doc, inst).map(|(p0, p1, _, _)| (p0, p1))
                };
                if let Some((p0, p1)) = endpoints {
                    if p0 != p1 && is_base_part(doc, p0) && is_base_part(doc, p1) {
                        self.outgoing.entry(p0).or_default().push(jref);
                    }
                }
            }
        }
        self.ready = true;
        self.doc_id = doc.id;
        self.workspace_ref = ws;
        self.tree_rev = doc.tree_revision;
    }
}

/// Solves forward kinematics for dirty edit-mode joints and propagates updated
/// `CFrame`s to downstream welded/jointed parts without echoing derived writes
/// back to `Reader::Plugins`.
fn solve_edit_joints(doc: &mut Document, dirty_joints: &HashSet<Ref>, index: &mut JointIndex) {
    if dirty_joints.is_empty() || doc.workspace().is_none() {
        return;
    }
    index.refresh(doc);

    let mut evaluated: HashMap<Ref, JointEdge> = HashMap::with_capacity(dirty_joints.len());
    let mut driven_parts: HashSet<Ref> = HashSet::new();
    for &jref in dirty_joints {
        if let Some(edge) = evaluate_joint(doc, jref) {
            driven_parts.insert(edge.part1);
            evaluated.insert(jref, edge);
        }
    }

    let mut solved_world: HashMap<Ref, Xform> = HashMap::new();
    let mut frontier: VecDeque<Ref> = VecDeque::new();
    let mut pending_updates: Vec<(Ref, Xform)> = Vec::new();

    // Seed BFS from root-most dirty joints whose Part0 is not itself driven by another dirty joint.
    let mut enqueue_seed = |edge: JointEdge, doc: &Document| {
        let Some(Variant::CFrame(cf0)) = doc.prop(edge.part0, "CFrame") else {
            return;
        };
        let xf0 = Xform::from_cframe(&cf0);
        solved_world.entry(edge.part0).or_insert(xf0);
        if !solved_world.contains_key(&edge.part1) {
            let xf1 = compose_xform(&xf0, &edge.relative);
            solved_world.insert(edge.part1, xf1);
            pending_updates.push((edge.part1, xf1));
            frontier.push_back(edge.part1);
        }
    };

    let mut any_root_seed = false;
    for &jref in dirty_joints {
        if let Some(&edge) = evaluated.get(&jref) {
            if !driven_parts.contains(&edge.part0) {
                any_root_seed = true;
                enqueue_seed(edge, doc);
            }
        }
    }
    if !any_root_seed {
        for &jref in dirty_joints {
            if let Some(&edge) = evaluated.get(&jref) {
                enqueue_seed(edge, doc);
            }
        }
    }

    while let Some(part_ref) = frontier.pop_front() {
        let Some(&base_xf) = solved_world.get(&part_ref) else {
            continue;
        };
        let Some(next_joints) = index.outgoing.get(&part_ref) else {
            continue;
        };
        for &jref in next_joints {
            let Some(edge) = evaluated.get(&jref).copied().or_else(|| evaluate_joint(doc, jref)) else {
                continue;
            };
            if solved_world.contains_key(&edge.part1) {
                continue;
            }
            let child_xf = compose_xform(&base_xf, &edge.relative);
            solved_world.insert(edge.part1, child_xf);
            pending_updates.push((edge.part1, child_xf));
            frontier.push_back(edge.part1);
        }
    }

    let cframe_prop = ustr("CFrame");
    let mut applied_any = false;
    for (part_ref, target_xf) in pending_updates {
        let unchanged = match doc.prop(part_ref, "CFrame") {
            Some(Variant::CFrame(prev_cf)) => {
                let prev = Xform::from_cframe(&prev_cf);
                (prev.pos - target_xf.pos).length() < 1e-4
                    && prev.rot.abs_diff_eq(target_xf.rot, 1e-5)
            }
            _ => false,
        };
        if unchanged {
            continue;
        }
        if let Some(inst) = doc.dom.get_by_ref_mut(part_ref) {
            inst.properties.insert(cframe_prop, Variant::CFrame(target_xf.to_cframe()));
            doc.mark_prop(part_ref, cframe_prop);
            applied_any = true;
        }
    }
    if applied_any {
        doc.discard_marks_for(Reader::Plugins);
    }
}

#[derive(Default)]
pub struct EditSync {
    parents: HashMap<Ref, Ref>,
    built: bool,
    selection: Vec<Ref>,
    joint_index: JointIndex,
}

impl EditSync {
    pub fn reset(&mut self) {
        self.parents.clear();
        self.built = false;
        self.selection.clear();
        self.joint_index.mark_stale();
    }

    pub fn note_selection(&mut self, d: &Document) {
        self.selection = d.selection.clone();
    }

    fn rebuild(&mut self, d: &Document) {
        self.parents.clear();
        self.joint_index.mark_stale();
        let root = d.dom.root_ref();
        for i in d.dom.descendants_of(root) {
            if i.referent() != root {
                self.parents.insert(i.referent(), i.parent());
            }
        }
        self.built = true;
    }

    /// Collects editor changes since the last frame. On the first call (or
    /// after `reset`), just snapshots the tree and discards prior marks.
    pub fn take(&mut self, d: &mut Document) -> Pending {
        let mut out = Pending::default();
        if !self.built {
            self.rebuild(d);
            d.discard_marks_for(Reader::Plugins);
            self.selection = d.selection.clone();
            return out;
        }
        match d.marks_for(Reader::Plugins) {
            Marks::All => {
                self.rebuild(d);
            }
            Marks::Some(list) => {
                let mut seen_props = HashSet::new();
                let mut seen_trees = HashSet::new();
                for m in list {
                    match m {
                        Mark::Prop(r, name) => {
                            if is_joint_link_prop(name.as_str()) {
                                self.joint_index.mark_stale();
                            }
                            if seen_props.insert((r, name)) {
                                out.props.push((r, name.to_string()));
                            }
                        }
                        Mark::Tree(r) => {
                            if !doc::in_unsaved_service(d, r) {
                                self.joint_index.mark_stale();
                            }
                            if seen_trees.insert(r) {
                                self.tree_change(d, r, &mut out);
                            }
                        }
                    }
                }
            }
        }
        if d.selection != self.selection {
            self.selection = d.selection.clone();
            out.selection_changed = true;
        }
        out
    }

    fn tree_change(&mut self, d: &Document, r: Ref, out: &mut Pending) {
        let root = d.dom.root_ref();
        if r == root {
            return;
        }
        let old = self.parents.get(&r).copied();
        let now = d.dom.get_by_ref(r).map(|i| i.parent());
        let in_model = now.is_some() && d.is_ancestor(root, r);
        let new = if in_model { now } else { None };
        if old == new {
            return;
        }
        let below = if d.dom.get_by_ref(r).is_some() {
            d.dom.descendants_of(r).map(|i| i.referent()).collect()
        } else {
            vec![r]
        };
        match new {
            Some(p) => {
                self.parents.insert(r, p);
                if d.dom.get_by_ref(r).is_some() {
                    for x in d.dom.descendants_of(r) {
                        if x.referent() != r {
                            self.parents.insert(x.referent(), x.parent());
                        }
                    }
                }
            }
            None => {
                for &x in &below {
                    self.parents.remove(&x);
                }
            }
        }
        out.trees.push((r, old.unwrap_or_else(Ref::none), new.unwrap_or_else(Ref::none), below));
    }

    /// Checks whether `r` previously lived inside an unsaved service (using the
    /// tracked parent map from before the current frame's reparents).
    fn previously_in_unsaved_service(&self, d: &Document, r: Ref) -> bool {
        let root = d.dom.root_ref();
        let mut cursor = r;
        for _ in 0..256 {
            let Some(&parent) = self.parents.get(&cursor) else {
                return false;
            };
            if parent == root {
                return d.dom.get_by_ref(cursor).is_some_and(|inst| {
                    doc::UNSAVED_SERVICES.contains(&inst.class.as_str())
                        || (cursor == r && doc::is_service(inst.class.as_str()))
                });
            }
            cursor = parent;
        }
        false
    }

    /// Updates `self.parents` for `r` and its subtree without building signal
    /// payloads, returning true if the instance's effective DataModel parent changed.
    fn sync_parent_map(&mut self, d: &Document, r: Ref) -> bool {
        let root = d.dom.root_ref();
        if r == root {
            return false;
        }
        let prev_parent = self.parents.get(&r).copied();
        let cur_parent = d.dom.get_by_ref(r).map(|i| i.parent());
        let next_parent = if cur_parent.is_some() && d.is_ancestor(root, r) {
            cur_parent
        } else {
            None
        };
        if prev_parent == next_parent {
            return false;
        }
        match next_parent {
            Some(p) => {
                self.parents.insert(r, p);
                if d.dom.get_by_ref(r).is_some() {
                    for desc in d.dom.descendants_of(r) {
                        if desc.referent() != r {
                            self.parents.insert(desc.referent(), desc.parent());
                        }
                    }
                }
            }
            None => {
                self.parents.remove(&r);
                if d.dom.get_by_ref(r).is_some() {
                    for desc in d.dom.descendants_of(r) {
                        self.parents.remove(&desc.referent());
                    }
                }
            }
        }
        true
    }

    /// Drains marks written by plugins during the just-finished frame and
    /// keeps the parent map current with them. Returns whether any of them
    /// was in the DataModel (a plugin edited the place), not only on
    /// plugin-owned instances outside it.
    pub fn after_frame(&mut self, d: &mut Document) -> bool {
        let marks = d.marks_for(Reader::Plugins);
        if let Marks::Some(ref list) = marks {
            if list.is_empty() {
                return false;
            }
        }
        let root = d.dom.root_ref();
        let active_camera = d.workspace().and_then(|ws| match d.prop(ws, "CurrentCamera") {
            Some(Variant::Ref(cam)) if d.exists(cam) => Some(cam),
            _ => None,
        });

        let mut touched = false;
        let mut dirty_joints: HashSet<Ref> = HashSet::new();
        let mut moved_parts: HashSet<Ref> = HashSet::new();

        match marks {
            Marks::Some(list) => {
                let mut visited_trees: HashSet<Ref> = HashSet::new();
                for m in list {
                    match m {
                        Mark::Tree(r) => {
                            if !doc::in_unsaved_service(d, r) {
                                self.joint_index.mark_stale();
                            }
                            if visited_trees.insert(r) {
                                let existed_in_dm = self.parents.contains_key(&r);
                                let was_unsaved = self.previously_in_unsaved_service(d, r);
                                let parent_changed = self.sync_parent_map(d, r);
                                let is_dirty = (existed_in_dm || parent_changed)
                                    && !was_unsaved
                                    && !doc::in_unsaved_service(d, r);
                                if is_dirty && debug_marks_enabled() {
                                    eprintln!(
                                        "plugin touched tree {:?} {:?}",
                                        d.class_of(r),
                                        d.dom.get_by_ref(r).map(|i| i.name.clone())
                                    );
                                }
                                touched |= is_dirty;
                            }
                        }
                        Mark::Prop(r, name) => {
                            let prop_name = name.as_str();
                            let inst_class = d.dom.get_by_ref(r).map(|i| i.class.as_str());
                            if is_joint_pose_prop(prop_name)
                                && inst_class.is_some_and(is_joint_class)
                            {
                                if is_joint_link_prop(prop_name) {
                                    self.joint_index.mark_stale();
                                }
                                dirty_joints.insert(r);
                            } else if prop_name == "CFrame"
                                && inst_class.is_some_and(|c| doc::is_a(c, "BasePart"))
                                && d.workspace().is_some_and(|ws| d.is_ancestor(ws, r))
                            {
                                moved_parts.insert(r);
                            }

                            let suppress_camera_view = active_camera == Some(r)
                                && inst_class == Some("Camera")
                                && matches!(
                                    prop_name,
                                    "CFrame" | "Focus" | "FieldOfView" | "CameraType" | "ViewportSize"
                                );
                            let suppress_rig_pose = prop_name == "Transform"
                                && matches!(
                                    inst_class,
                                    Some("Motor6D" | "AnimationConstraint" | "Bone")
                                );
                            let is_dirty = !suppress_camera_view
                                && !suppress_rig_pose
                                && (r == root || self.parents.contains_key(&r))
                                && !self.previously_in_unsaved_service(d, r)
                                && !doc::in_unsaved_service(d, r);
                            if is_dirty && debug_marks_enabled() {
                                eprintln!("plugin touched {:?}.{name}", d.class_of(r));
                            }
                            touched |= is_dirty;
                        }
                    }
                }
            }
            Marks::All => {
                self.rebuild(d);
                self.joint_index.refresh(d);
                dirty_joints.extend(self.joint_index.all_joints.iter().copied());
                touched = true;
            }
        }

        if !moved_parts.is_empty() {
            self.joint_index.refresh(d);
            for &p0 in &moved_parts {
                if let Some(joints) = self.joint_index.outgoing.get(&p0) {
                    for &jref in joints {
                        if rostudio_core::body::joint_enabled(d, jref) {
                            dirty_joints.insert(jref);
                        }
                    }
                }
            }
        }
        solve_edit_joints(d, &dirty_joints, &mut self.joint_index);
        touched
    }
}

#[derive(Default)]
pub struct Pending {
    pub trees: Vec<(Ref, Ref, Ref, Vec<Ref>)>,
    pub props: Vec<(Ref, String)>,
    pub selection_changed: bool,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.trees.is_empty() && self.props.is_empty() && !self.selection_changed
    }

    /// Fires the collected signals on `rt`. For removed instances that the
    /// editor put in limbo (undo/delete), lends them back to the DOM for the
    /// frame so Lua handlers can read them; returns the lent refs so the
    /// caller can return them to limbo after the frame.
    pub fn fire(self, rt: &Runtime) -> Vec<Ref> {
        let mut lent = Vec::new();
        for (r, old, new, below) in self.trees {
            if new.is_none() {
                let immediate = {
                    let Ok(mut w) = rostudio_engine::runtime::world(&rt.lua) else { continue };
                    if w.dm().unlimbo(r) {
                        lent.push(r);
                    }
                    w.signal_mode == rostudio_engine::runtime::signal_timing::SignalMode::Immediate
                };
                if immediate && old.is_some() {
                    let back = rostudio_engine::runtime::world(&rt.lua).is_ok_and(|mut w| {
                        let ok = w.d().exists(r) && w.d().exists(old);
                        if ok {
                            w.dm().dom.transfer_within(r, old);
                        }
                        ok
                    });
                    if back {
                        if let Err(e) = rostudio_engine::runtime::fire_descendant_removing(&rt.lua, old, &below) {
                            rt.report_error(&e);
                        }
                        rt.dispatch();
                        if let Ok(mut w) = rostudio_engine::runtime::world(&rt.lua) {
                            if w.d().exists(r) {
                                w.dm().dom.transfer_within(r, Ref::none());
                            }
                        }
                        if let Err(e) = rostudio_engine::runtime::fire_parent_signals_opts(&rt.lua, r, old, new, below, false) {
                            rt.report_error(&e);
                        }
                        continue;
                    }
                }
            }
            if let Err(e) = rostudio_engine::runtime::fire_parent_signals(&rt.lua, r, old, new, below) {
                rt.report_error(&e);
            }
        }
        for (r, name) in self.props {
            rt.notify_prop(r, &name);
        }
        if self.selection_changed {
            let sel = rostudio_engine::runtime::world(&rt.lua).ok().and_then(|w| {
                let d = w.d();
                d.find_child(d.dom.root_ref(), "Selection")
            });
            if let Some(sel) = sel {
                let _ = rt.fire(sel, "SelectionChanged", vec![]);
                let _ = rt.fire(sel, "SelectionChangedThisFrame", vec![]);
            }
        }
        lent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::InstanceBuilder;

    #[test]
    fn camera_view_properties_stay_clean() {
        let mut doc = Document::empty();
        doc.ensure_services();
        let cam = doc.ensure_current_camera().expect("camera");
        let mut sync = EditSync::default();
        let _ = sync.take(&mut doc);

        for prop in ["CFrame", "Focus", "FieldOfView", "CameraType", "ViewportSize"] {
            doc.mark_prop(cam, ustr(prop));
        }
        assert!(!sync.after_frame(&mut doc));

        doc.mark_prop(cam, ustr("Name"));
        assert!(sync.after_frame(&mut doc));
    }

    #[test]
    fn moving_part0_updates_motor6d_part1_without_echo() {
        let mut doc = Document::empty();
        doc.ensure_services();
        let ws = doc.workspace().expect("workspace");

        let p0 = doc.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("RootPart")
                .with_property("CFrame", Variant::CFrame(identity_xform().to_cframe())),
        );
        let p1 = doc.dom.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("Torso")
                .with_property("CFrame", Variant::CFrame(Xform { pos: Vec3::new(0.0, 2.0, 0.0), rot: Mat3::IDENTITY }.to_cframe())),
        );
        doc.dom.insert(
            p0,
            InstanceBuilder::new("Motor6D")
                .with_name("RootJoint")
                .with_property("Part0", Variant::Ref(p0))
                .with_property("Part1", Variant::Ref(p1))
                .with_property("C0", Variant::CFrame(Xform { pos: Vec3::new(0.0, 2.0, 0.0), rot: Mat3::IDENTITY }.to_cframe()))
                .with_property("C1", Variant::CFrame(identity_xform().to_cframe()))
                .with_property("Transform", Variant::CFrame(Xform { pos: Vec3::new(0.0, 1.0, 0.0), rot: Mat3::IDENTITY }.to_cframe())),
        );

        let mut sync = EditSync::default();
        let _ = sync.take(&mut doc);

        let moved = Xform { pos: Vec3::new(10.0, 5.0, -3.0), rot: Mat3::IDENTITY };
        doc.dom.get_by_ref_mut(p0).unwrap().properties.insert(ustr("CFrame"), Variant::CFrame(moved.to_cframe()));
        doc.mark_prop(p0, ustr("CFrame"));
        assert!(sync.after_frame(&mut doc));

        let Some(Variant::CFrame(cf)) = doc.prop(p1, "CFrame") else { panic!("missing CFrame") };
        assert!((Xform::from_cframe(&cf).pos - Vec3::new(10.0, 8.0, -3.0)).length() < 1e-4);
        assert!(sync.take(&mut doc).props.is_empty());
    }

    #[test]
    fn weld_chain_preserves_offsets_across_parts() {
        let mut doc = Document::empty();
        doc.ensure_services();
        let ws = doc.workspace().expect("workspace");

        let p0_init = Xform { pos: Vec3::new(1.0, 2.0, 3.0), rot: Mat3::IDENTITY };
        let rel1 = Xform { pos: Vec3::new(3.0, 1.0, -2.0), rot: Mat3::IDENTITY };
        let p1_init = compose_xform(&p0_init, &rel1);
        let rel2 = Xform { pos: Vec3::new(0.0, 4.0, 0.0), rot: Mat3::IDENTITY };
        let p2_init = compose_xform(&p1_init, &rel2);

        let p0 = doc.dom.insert(ws, InstanceBuilder::new("Part").with_property("CFrame", Variant::CFrame(p0_init.to_cframe())));
        let p1 = doc.dom.insert(ws, InstanceBuilder::new("Part").with_property("CFrame", Variant::CFrame(p1_init.to_cframe())));
        let p2 = doc.dom.insert(ws, InstanceBuilder::new("Part").with_property("CFrame", Variant::CFrame(p2_init.to_cframe())));
        doc.dom.insert(
            p0,
            InstanceBuilder::new("WeldConstraint")
                .with_property("Part0Internal", Variant::Ref(p0))
                .with_property("Part1Internal", Variant::Ref(p1))
                .with_property("CFrame0", Variant::CFrame(rel1.to_cframe()))
                .with_property("State", Variant::Int32(3)),
        );
        doc.dom.insert(
            p1,
            InstanceBuilder::new("WeldConstraint")
                .with_property("Part0Internal", Variant::Ref(p1))
                .with_property("Part1Internal", Variant::Ref(p2)),
        );

        let mut sync = EditSync::default();
        let _ = sync.take(&mut doc);

        let moved = Xform { pos: Vec3::new(10.0, 0.0, 5.0), rot: Mat3::IDENTITY };
        doc.dom.get_by_ref_mut(p0).unwrap().properties.insert(ustr("CFrame"), Variant::CFrame(moved.to_cframe()));
        doc.mark_prop(p0, ustr("CFrame"));
        assert!(sync.after_frame(&mut doc));

        let Some(Variant::CFrame(cf1)) = doc.prop(p1, "CFrame") else { panic!() };
        let Some(Variant::CFrame(cf2)) = doc.prop(p2, "CFrame") else { panic!() };
        assert!((Xform::from_cframe(&cf1).pos - Vec3::new(13.0, 1.0, 3.0)).length() < 1e-4);
        assert!((Xform::from_cframe(&cf2).pos - Vec3::new(13.0, 5.0, 3.0)).length() < 1e-4);
    }

    #[test]
    fn ephemeral_rig_transform_solves_without_dirtying() {
        let mut doc = Document::empty();
        doc.ensure_services();
        let ws = doc.workspace().expect("workspace");

        let p0 = doc.dom.insert(ws, InstanceBuilder::new("Part").with_property("CFrame", Variant::CFrame(identity_xform().to_cframe())));
        let p1 = doc.dom.insert(ws, InstanceBuilder::new("Part").with_property("CFrame", Variant::CFrame(identity_xform().to_cframe())));
        let motor = doc.dom.insert(
            p0,
            InstanceBuilder::new("Motor6D")
                .with_property("Part0", Variant::Ref(p0))
                .with_property("Part1", Variant::Ref(p1))
                .with_property("C0", Variant::CFrame(identity_xform().to_cframe()))
                .with_property("C1", Variant::CFrame(identity_xform().to_cframe())),
        );
        let bone = doc.dom.insert(p0, InstanceBuilder::new("Bone"));

        let mut sync = EditSync::default();
        let _ = sync.take(&mut doc);

        let posed = Xform { pos: Vec3::new(0.0, 2.5, 0.0), rot: Mat3::IDENTITY };
        doc.dom.get_by_ref_mut(motor).unwrap().properties.insert(ustr("Transform"), Variant::CFrame(posed.to_cframe()));
        doc.mark_prop(motor, ustr("Transform"));
        doc.mark_prop(bone, ustr("Transform"));
        assert!(!sync.after_frame(&mut doc));

        let Some(Variant::CFrame(cf1)) = doc.prop(p1, "CFrame") else { panic!() };
        assert!((Xform::from_cframe(&cf1).pos - posed.pos).length() < 1e-4);

        doc.mark_prop(motor, ustr("C0"));
        assert!(sync.after_frame(&mut doc));
        doc.mark_prop(bone, ustr("CFrame"));
        assert!(sync.after_frame(&mut doc));
    }
}
