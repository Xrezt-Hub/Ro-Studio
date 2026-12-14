//! The detail page's 3D preview: the asset's model is downloaded and
//! decoded on a worker, then put into an orphan ViewportFrame in the open
//! document (Parent nil: not in the DataModel, never saved, never in
//! Explorer or Play, as plugin-owned instances are) and drawn by the 3D
//! view's own ViewportFrame renderer (vf_render.rs) into a texture the
//! page shows, with its own orbit camera (drag to turn, wheel to zoom).
//! Meshes, textures and materials load through the normal asset pipeline.

use std::collections::HashMap;
use std::time::Instant;

use glam::{Mat3, Vec3};
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::{Instance, InstanceBuilder, WeakDom};

use super::api::Failure;
use rostudio_core::math::Xform;

const MAX_CACHED_TREES: usize = 32;
const OPAQUE_CUTOFF: f32 = 0.999;

/// One row of the instance tree view.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub depth: usize,
    pub class: String,
    pub name: String,
}

pub enum PState {
    Loading,
    Loaded(Box<WeakDom>),
    Installed { vf: Ref, center: Vec3, radius: f32, has_visible_3d: bool },
    Failed(String),
}

#[derive(Debug, Clone, Copy)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        // Studio's preview starts looking at the model's front, a little from above.
        Orbit { yaw: 0.6, pitch: -0.35, zoom: 1.0 }
    }
}

#[derive(Default)]
pub struct Previews {
    pub state: HashMap<u64, PState>,
    pub trees: HashMap<u64, Vec<TreeRow>>,
    pub orbit: Orbit,
    /// Set by the page each frame it shows a 3D preview: (asset, pixel size).
    pub shown: Option<(u64, [u32; 2])>,
    last_shown: Option<Instant>,
    /// The texture the renderer drew the shown preview into.
    pub texture: Option<(u64, egui::TextureId, [u32; 2])>,
    doc_id: Option<u64>,
    /// Frames to destroy once the renderer let go of them.
    dying: Vec<(Ref, u32)>,
}

impl Previews {
    pub fn wants(&self, id: u64) -> bool {
        !self.state.contains_key(&id)
    }

    pub fn start(&mut self, id: u64) {
        self.state.insert(id, PState::Loading);
    }

    fn trim_tree_cache(&mut self, max_entries: usize, pinned: Option<u64>) {
        while self.trees.len() > max_entries {
            let candidate = self.trees.keys().copied().find(|&k| Some(k) != pinned);
            match candidate {
                Some(key) => {
                    self.trees.remove(&key);
                }
                None => break,
            }
        }
    }

    pub fn loaded(&mut self, id: u64, r: Result<WeakDom, Failure>) {
        match r {
            Ok(dom) => {
                if !self.trees.contains_key(&id) {
                    let active = self.shown.map(|(shown_id, _)| shown_id);
                    self.trim_tree_cache(MAX_CACHED_TREES.saturating_sub(1), active);
                }
                self.trees.insert(id, tree_rows(&dom));
                self.state.insert(id, PState::Loaded(Box::new(dom)));
            }
            Err(e) => {
                self.state.insert(id, PState::Failed(e.describe()));
            }
        }
    }

    pub fn show(&mut self, id: u64, size: [u32; 2]) {
        self.shown = Some((id, size));
        self.last_shown = Some(Instant::now());
    }

    /// Editor side, once a frame before the 3D view draws: installs a
    /// loaded model into the document, forgets frames of a closed page,
    /// and returns the frames to draw with their requests.
    pub fn frames(&mut self, doc: &mut rostudio_core::doc::Document) -> HashMap<Ref, rostudio_render::render::vf::Request> {
        if self.doc_id != Some(doc.id) {
            // A new document: the old one's frames went with it.
            self.doc_id = Some(doc.id);
            self.dying.clear();
            for s in self.state.values_mut() {
                if matches!(s, PState::Installed { .. }) {
                    *s = PState::Failed("Reopen the page to see the preview.".into());
                }
            }
            self.state.retain(|_, s| !matches!(s, PState::Failed(_)));
        }
        // Frames no longer shown for a moment: destroyed (two frames after the
        // renderer stopped asking for them, so the scene dropped their parts).
        self.dying.retain_mut(|(r, n)| {
            *n += 1;
            if *n > 2 {
                if doc.dom.get_by_ref(*r).is_some() {
                    doc.dom.destroy(*r);
                }
                false
            } else {
                true
            }
        });
        let stale = self.last_shown.is_none_or(|t| t.elapsed().as_secs_f32() > 0.5);
        if stale {
            self.shown = None;
        }
        let shown = self.shown.map(|s| s.0);
        let stale_ids: Vec<u64> = self
            .state
            .keys()
            .copied()
            .filter(|&id| Some(id) != shown)
            .collect();
        for id in stale_ids {
            match self.state.get(&id) {
                Some(PState::Installed { vf, .. }) => {
                    self.dying.push((*vf, 0));
                    self.state.remove(&id);
                }
                Some(PState::Loaded(_)) => {
                    self.state.remove(&id);
                }
                _ => {}
            }
        }
        self.trim_tree_cache(MAX_CACHED_TREES, shown);
        let mut out = HashMap::new();
        let Some((id, size)) = self.shown else { return out };
        if let Some(PState::Loaded(_)) = self.state.get(&id) {
            let Some(PState::Loaded(dom)) = self.state.remove(&id) else { return out };
            let mut dom = *dom;
            let vf = doc.dom.insert(Ref::none(), InstanceBuilder::new("ViewportFrame").with_name("ToolboxPreview"));
            let roots = dom.root().children().to_vec();
            for r in roots {
                dom.transfer(r, &mut doc.dom, vf);
            }
            let (center, radius) = match super::insert::aabb(&doc.dom, &[vf]) {
                Some((lo, hi)) => ((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(0.5)),
                None => (Vec3::ZERO, 2.0),
            };
            let has_visible_3d = subtree_has_visible_3d(&doc.dom, vf);
            self.orbit = Orbit::default();
            self.state.insert(id, PState::Installed { vf, center, radius, has_visible_3d });
        }
        if let Some(PState::Installed { vf, center, radius, has_visible_3d: true }) = self.state.get(&id) {
            let fov = 70f32.to_radians();
            let dist = radius / (fov * 0.5).tan() * 1.05 * self.orbit.zoom;
            let rot = Mat3::from_rotation_y(self.orbit.yaw) * Mat3::from_rotation_x(self.orbit.pitch);
            let pos = *center + rot * Vec3::new(0.0, 0.0, dist);
            let fwd = (*center - pos).normalize_or_zero();
            let right = fwd.cross(Vec3::Y).normalize_or_zero();
            let up = right.cross(fwd);
            let cam = Xform { pos, rot: Mat3::from_cols(right, up, -fwd) };
            out.insert(
                *vf,
                rostudio_render::render::vf::Request {
                    size: [size[0].max(16), size[1].max(16)],
                    cam,
                    fov_y: fov,
                    ambient: [0.62, 0.62, 0.64],
                    light: [0.62, 0.62, 0.62],
                    light_dir: Vec3::new(-0.4, -1.0, -0.6).normalize(),
                    background: [0.0, 0.0, 0.0, 0.0],
                },
            );
        }
        out
    }

    /// After the renderer drew: remember the shown frame's texture.
    pub fn set_texture(&mut self, tex: impl Fn(Ref) -> Option<(egui::TextureId, [u32; 2])>) {
        self.texture = None;
        let Some((id, _)) = self.shown else { return };
        if let Some(PState::Installed { vf, .. }) = self.state.get(&id) {
            if let Some((t, s)) = tex(*vf) {
                self.texture = Some((id, t, s));
            }
        }
    }
}

fn is_renderable_part_class(class: &str) -> bool {
    matches!(
        class,
        "Part"
            | "WedgePart"
            | "CornerWedgePart"
            | "TrussPart"
            | "MeshPart"
            | "UnionOperation"
            | "NegateOperation"
            | "IntersectOperation"
            | "SpawnLocation"
            | "Seat"
            | "VehicleSeat"
            | "SkateboardPlatform"
            | "FlagStand"
    )
}

fn is_non_viewport_overlay(class: &str) -> bool {
    matches!(class, "BillboardGui" | "SurfaceGui" | "ParticleEmitter" | "Beam" | "Trail")
}

fn read_transparency(inst: &Instance) -> f32 {
    match inst.properties.get(&rbx_dom_weak::ustr("Transparency")) {
        Some(Variant::Float32(v)) => *v,
        Some(Variant::Float64(v)) => *v as f32,
        _ => 0.0,
    }
}

fn has_decal_texture(inst: &Instance) -> bool {
    ["Texture", "TextureContent"].into_iter().any(|prop| {
        match inst.properties.get(&rbx_dom_weak::ustr(prop)) {
            Some(Variant::ContentId(cid)) => !cid.as_str().is_empty(),
            Some(Variant::Content(content)) => content.as_uri().is_some_and(|u| !u.is_empty()),
            Some(Variant::String(uri)) => !uri.is_empty(),
            _ => false,
        }
    })
}

/// Checks whether the previewed subtree contains visible 3D geometry that the
/// ViewportFrame renderer can display. Assets built solely from invisible parts
/// plus 2D overlays (such as BillboardGui/Beam rigs) fall back to their 2D thumbnail.
fn subtree_has_visible_3d(dom: &WeakDom, root: Ref) -> bool {
    let mut found_opaque_part = false;
    let mut found_textured_decal = false;
    let mut found_2d_overlay = false;
    let mut pending = vec![root];

    while let Some(node_ref) = pending.pop() {
        let Some(inst) = dom.get_by_ref(node_ref) else { continue };
        let cls = inst.class.as_str();
        if is_non_viewport_overlay(cls) {
            found_2d_overlay = true;
        } else if matches!(cls, "Decal" | "Texture") {
            let on_part = dom
                .get_by_ref(inst.parent())
                .is_some_and(|par| is_renderable_part_class(par.class.as_str()));
            if on_part
                && read_transparency(inst) < OPAQUE_CUTOFF
                && has_decal_texture(inst)
                && !inst.name.eq_ignore_ascii_case("face")
            {
                found_textured_decal = true;
            }
        } else if is_renderable_part_class(cls) && read_transparency(inst) < OPAQUE_CUTOFF {
            found_opaque_part = true;
        }
        pending.extend_from_slice(inst.children());
    }

    found_opaque_part || (found_textured_decal && !found_2d_overlay)
}

/// The model's instances, depth first (the detail page's tree view).
pub fn tree_rows(dom: &WeakDom) -> Vec<TreeRow> {
    let mut out = Vec::new();
    let mut stack: Vec<(Ref, usize)> = dom.root().children().iter().rev().map(|r| (*r, 0)).collect();
    while let Some((r, d)) = stack.pop() {
        let Some(i) = dom.get_by_ref(r) else { continue };
        out.push(TreeRow { depth: d, class: i.class.to_string(), name: i.name.clone() });
        if out.len() >= 2000 {
            break;
        }
        for c in i.children().iter().rev() {
            stack.push((*c, d + 1));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::types::ContentId;

    #[test]
    fn tree_cache_caps_at_32_and_preserves_shown() {
        let mut previews = Previews::default();
        previews.show(1, [128, 128]);
        for id in 1..=40u64 {
            let dom = WeakDom::new(InstanceBuilder::new("DataModel"));
            previews.loaded(id, Ok(dom));
        }
        assert_eq!(previews.trees.len(), MAX_CACHED_TREES);
        assert!(previews.trees.contains_key(&1));
    }

    #[test]
    fn visible_3d_detection_distinguishes_parts_decals_and_billboards() {
        let mut dom = WeakDom::new(InstanceBuilder::new("DataModel"));
        let root = dom.root_ref();
        let invisible_part = dom.insert(
            root,
            InstanceBuilder::new("Part").with_property("Transparency", Variant::Float32(1.0)),
        );
        dom.insert(invisible_part, InstanceBuilder::new("BillboardGui"));
        assert!(!subtree_has_visible_3d(&dom, root));

        let mut dom_decal = WeakDom::new(InstanceBuilder::new("DataModel"));
        let r2 = dom_decal.root_ref();
        let holder = dom_decal.insert(
            r2,
            InstanceBuilder::new("Part").with_property("Transparency", Variant::Float32(1.0)),
        );
        dom_decal.insert(
            holder,
            InstanceBuilder::new("Decal")
                .with_name("Poster")
                .with_property("Texture", Variant::ContentId(ContentId::from("rbxassetid://99"))),
        );
        assert!(subtree_has_visible_3d(&dom_decal, r2));

        let mut dom_solid = WeakDom::new(InstanceBuilder::new("DataModel"));
        let r3 = dom_solid.root_ref();
        dom_solid.insert(r3, InstanceBuilder::new("MeshPart"));
        assert!(subtree_has_visible_3d(&dom_solid, r3));
    }
}
