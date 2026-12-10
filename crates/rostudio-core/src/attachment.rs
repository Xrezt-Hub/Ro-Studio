//! Attachment and Bone transform chain resolution relative to their owning `BasePart`.
//!
//! Ancestor `Bone.Transform` offsets propagate to all descendant attachments and bones,
//! while a `Bone`'s own `Transform` is included only when `transformed` is `true`.

use glam::{Mat3, Vec3};
use rbx_dom_weak::types::{Ref, Variant};

use crate::doc::{self, Document};
use crate::math::Xform;

const IDENTITY_XFORM: Xform = Xform {
    pos: Vec3::ZERO,
    rot: Mat3::IDENTITY,
};

/// Upper bound on ancestor traversal depth to guard against malformed parent loops.
const MAX_CHAIN_DEPTH: usize = 4096;

#[inline]
fn read_cframe(doc: &Document, target: Ref, prop: &str) -> Xform {
    match doc.prop(target, prop) {
        Some(Variant::CFrame(cf)) => Xform::from_cframe(&cf),
        _ => IDENTITY_XFORM,
    }
}

/// Composes two rigid transforms (`a * b`).
#[inline]
pub fn compose(a: Xform, b: Xform) -> Xform {
    Xform {
        pos: a.apply(b.pos),
        rot: a.rot * b.rot,
    }
}

/// Local transform of an Attachment or Bone (`CFrame`, plus `Transform` for a
/// `Bone` when `transformed` is true).
pub fn local(d: &Document, r: Ref, transformed: bool) -> Xform {
    let base = read_cframe(d, r, "CFrame");
    if transformed && d.class_of(r).is_some_and(|c| c == "Bone") {
        compose(base, read_cframe(d, r, "Transform"))
    } else {
        base
    }
}

/// Walks upward from `start` collecting `Attachment`/`Bone` instances until an
/// owning `BasePart` (or DOM root) is reached. Returns `None` on depth overflow.
fn walk_to_base_part(d: &Document, start: Ref) -> Option<(Option<Ref>, Vec<Ref>)> {
    let mut chain = Vec::new();
    let mut cur = start;
    for _ in 0..MAX_CHAIN_DEPTH {
        let Some(inst) = d.dom.get_by_ref(cur) else {
            return Some((None, chain));
        };
        if doc::is_a(&inst.class, "Attachment") {
            chain.push(cur);
            cur = inst.parent();
        } else if doc::is_a(&inst.class, "BasePart") {
            let owner = (inst.class != "Terrain").then_some(cur);
            return Some((owner, chain));
        } else {
            cur = inst.parent();
        }
    }
    None
}

fn fold_chain(d: &Document, initial: Xform, chain: &[Ref], transformed: bool) -> Xform {
    chain
        .iter()
        .rev()
        .fold(initial, |acc, &node| compose(acc, local(d, node, transformed)))
}

/// World-space transform of `r`'s parent frame (owning `BasePart` plus any
/// intervening `Attachment`/`Bone` ancestors).
pub fn parent(d: &Document, r: Ref, transformed: bool) -> Option<Xform> {
    let start = d.dom.get_by_ref(r)?.parent();
    let (owner, chain) = walk_to_base_part(d, start)?;
    let base = owner.map_or(IDENTITY_XFORM, |part| read_cframe(d, part, "CFrame"));
    Some(fold_chain(d, base, &chain, transformed))
}

/// World-space transform of Attachment/Bone `r`. Ancestor `Bone.Transform`
/// values are always applied; `transformed` controls `r`'s own `Bone.Transform`.
pub fn world(d: &Document, r: Ref, transformed: bool) -> Option<Xform> {
    Some(compose(parent(d, r, true)?, local(d, r, transformed)))
}

/// Resolves the owning non-Terrain `BasePart` and the transform of `r` relative
/// to that part.
pub fn in_part(d: &Document, r: Ref, transformed: bool) -> Option<(Ref, Xform)> {
    let (owner, chain) = walk_to_base_part(d, r)?;
    let part = owner?;
    Some((part, fold_chain(d, IDENTITY_XFORM, &chain, transformed)))
}

/// Appends `r` and all ancestor `Attachment`/`Bone` refs up to the owning `BasePart`.
pub fn bone_ancestors(d: &Document, r: Ref, out: &mut Vec<Ref>) {
    let mut cur = r;
    for _ in 0..MAX_CHAIN_DEPTH {
        let Some(inst) = d.dom.get_by_ref(cur) else {
            break;
        };
        if doc::is_a(&inst.class, "Attachment") {
            out.push(cur);
            cur = inst.parent();
        } else if doc::is_a(&inst.class, "BasePart") {
            break;
        } else {
            cur = inst.parent();
        }
    }
}

/// Returns `true` if `r` or any ancestor before the owning `BasePart` is a `Bone`.
pub fn has_bone_in_chain(d: &Document, r: Ref) -> bool {
    let mut cur = r;
    for _ in 0..MAX_CHAIN_DEPTH {
        let Some(inst) = d.dom.get_by_ref(cur) else {
            return false;
        };
        if inst.class == "Bone" {
            return true;
        }
        if doc::is_a(&inst.class, "BasePart") {
            return false;
        }
        cur = inst.parent();
    }
    false
}

#[cfg(test)]
#[path = "selftest/attachment.rs"]
mod tests;
