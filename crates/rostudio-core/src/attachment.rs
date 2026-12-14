//! Transform chain resolution for `Attachment` and `Bone` instances.
//!
//! Each `Bone`'s `Transform` offset is inherited by descendant attachments and
//! bones; the target `Bone`'s own `Transform` is applied only when `transformed`
//! is requested.

use glam::{Mat3, Vec3};
use rbx_dom_weak::types::{Ref, Variant};

use crate::doc::{self, Document};
use crate::math::Xform;

/// Safety bound against cyclic parent links in malformed DOMs.
const CHAIN_HOP_LIMIT: usize = 4096;

#[inline]
fn xform_identity() -> Xform {
    Xform {
        pos: Vec3::ZERO,
        rot: Mat3::IDENTITY,
    }
}

#[inline]
fn cframe_prop(doc: &Document, id: Ref, key: &str) -> Xform {
    match doc.prop(id, key) {
        Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf),
        _ => xform_identity(),
    }
}

/// Rigid transform composition (`a * b`).
#[inline]
pub fn compose(a: Xform, b: Xform) -> Xform {
    Xform {
        pos: a.apply(b.pos),
        rot: a.rot * b.rot,
    }
}

/// Local-space transform of an `Attachment` or `Bone`.
/// Includes `Bone.Transform` when `transformed` is `true`.
pub fn local(d: &Document, r: Ref, transformed: bool) -> Xform {
    let cf = cframe_prop(d, r, "CFrame");
    if transformed && d.class_of(r).as_deref() == Some("Bone") {
        compose(cf, cframe_prop(d, r, "Transform"))
    } else {
        cf
    }
}

enum ChainStop {
    Part(Option<Ref>),
    Cycle,
}

/// Ascends parent links from `origin`, collecting every `Attachment`/`Bone`
/// encountered until a `BasePart` or the DOM root is reached.
fn collect_chain(doc: &Document, origin: Ref) -> (ChainStop, Vec<Ref>) {
    let mut nodes = Vec::new();
    let mut cursor = origin;
    let mut hops = 0usize;
    while hops < CHAIN_HOP_LIMIT {
        let Some(inst) = doc.dom.get_by_ref(cursor) else {
            return (ChainStop::Part(None), nodes);
        };
        if doc::is_a(&inst.class, "Attachment") {
            nodes.push(cursor);
            cursor = inst.parent();
        } else if doc::is_a(&inst.class, "BasePart") {
            let host = if inst.class == "Terrain" {
                None
            } else {
                Some(cursor)
            };
            return (ChainStop::Part(host), nodes);
        } else {
            cursor = inst.parent();
        }
        hops += 1;
    }
    (ChainStop::Cycle, nodes)
}

#[inline]
fn apply_chain(doc: &Document, mut acc: Xform, nodes: &[Ref], transformed: bool) -> Xform {
    for &id in nodes.iter().rev() {
        acc = compose(acc, local(doc, id, transformed));
    }
    acc
}

/// World-space transform of `r`'s parent frame (host `BasePart` plus any
/// intervening `Attachment`/`Bone` ancestors).
pub fn parent(d: &Document, r: Ref, transformed: bool) -> Option<Xform> {
    let first_parent = d.dom.get_by_ref(r)?.parent();
    let (stop, chain) = collect_chain(d, first_parent);
    let ChainStop::Part(host) = stop else {
        return None;
    };
    let root_xf = match host {
        Some(part_ref) => cframe_prop(d, part_ref, "CFrame"),
        None => xform_identity(),
    };
    Some(apply_chain(d, root_xf, &chain, transformed))
}

/// World-space transform of `Attachment`/`Bone` `r`.
/// Ancestor `Bone.Transform` offsets are always applied; `transformed` toggles `r`'s own.
pub fn world(d: &Document, r: Ref, transformed: bool) -> Option<Xform> {
    Some(compose(parent(d, r, true)?, local(d, r, transformed)))
}

/// Finds the owning non-Terrain `BasePart` for `r` and returns `(part_ref, part_local_xform)`.
pub fn in_part(d: &Document, r: Ref, transformed: bool) -> Option<(Ref, Xform)> {
    let (stop, chain) = collect_chain(d, r);
    let ChainStop::Part(Some(part_ref)) = stop else {
        return None;
    };
    Some((part_ref, apply_chain(d, xform_identity(), &chain, transformed)))
}

/// Appends `r` and every ancestor `Attachment`/`Bone` up to the owning `BasePart` into `out`.
pub fn bone_ancestors(d: &Document, r: Ref, out: &mut Vec<Ref>) {
    let mut cursor = r;
    for _ in 0..CHAIN_HOP_LIMIT {
        let Some(inst) = d.dom.get_by_ref(cursor) else {
            return;
        };
        if doc::is_a(&inst.class, "Attachment") {
            out.push(cursor);
            cursor = inst.parent();
        } else if doc::is_a(&inst.class, "BasePart") {
            return;
        } else {
            cursor = inst.parent();
        }
    }
}

/// Returns `true` when `r` or any ancestor prior to its owning `BasePart` is a `Bone`.
pub fn has_bone_in_chain(d: &Document, r: Ref) -> bool {
    let mut cursor = r;
    for _ in 0..CHAIN_HOP_LIMIT {
        let Some(inst) = d.dom.get_by_ref(cursor) else {
            return false;
        };
        if inst.class == "Bone" {
            return true;
        }
        if doc::is_a(&inst.class, "BasePart") {
            return false;
        }
        cursor = inst.parent();
    }
    false
}

#[cfg(test)]
#[path = "selftest/attachment.rs"]
mod tests;
