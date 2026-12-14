//! StudioService members plugins call (GetClassIcon, PromptImportFile(s),
//! GizmoRaycast), the File objects PromptImportFile returns, and the
//! dialog-backed Plugin / PluginManager calls (PromptForExistingAssetId,
//! PromptSaveSelection, ImportFbxRig / ImportFbxAnimation, ExportPlace /
//! ExportSelection). StudioService's properties are testing_studio.rs's.
//!
//! Measured in Studio 0.747 (checks/plugins/services/captures/
//! history2.txt `icon.*`, misc.txt `icon.*`, dialogs.txt):
//! - GetClassIcon(name) → {Image = "rbxasset://studio_svg_textures/Shared/
//!   InsertableObjects/<Theme>/Standard/<Class>.png", ImageRectOffset =
//!   0,0, ImageRectSize = 16,16} for the 330 classes Studio ships an icon
//!   for (studio_class_icons.txt, the file names in Studio's content); any
//!   other class (BasePart, Plugin, FlagStand…: no fallback to a
//!   superclass) → the Placeholder icon; not a class → "GetClassIcon: X is
//!   not a Roblox class."
//! - PromptImportFile(s): a native Open dialog; cancel → nil / {}.
//! - ImportFbxRig / ImportFbxAnimation: Studio's "Open 3D File (FBX, OBJ,
//!   GLB, GLTF)" dialog; cancel → error "No file selected". A picked file's
//!   animation becomes a KeyframeSequence in Workspace (api_fbx_anim.rs).
//! - PromptForExistingAssetId(type): the asset picker; cancel → 0; a type
//!   that isn't an AssetType → "Requested asset type is not supported."
//! - PromptSaveSelection(name): a Save As dialog, even with nothing
//!   selected; true when cancelled too.
//! - PluginManager():ExportPlace / ExportSelection: open their "Export
//!   Place" / "Export Selection" save dialog and return at once.
//! Every dialog is a `prompts.rs` prompt: the editor shows it, the harness
//! answers it (`--action plugin-prompt:<answer>@S`).

use std::collections::HashMap;
use std::path::PathBuf;

use mlua::{Lua, MultiValue, Table, Value};
use rbx_dom_weak::types::{Ref, Variant};
use rbx_dom_weak::InstanceBuilder;

use super::*;
use crate::plugin_host::prompts::{self, Answer, PromptKind};

const ICONS: &str = include_str!("studio_class_icons.txt");

fn has_icon(class: &str) -> bool {
    use std::sync::OnceLock;
    static SET: OnceLock<std::collections::HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| ICONS.lines().map(str::trim).filter(|l| !l.is_empty()).collect()).contains(class)
}

fn is_class(name: &str) -> bool {
    rostudio_core::doc::db().classes.contains_key(name) || rostudio_core::api::get().is_some_and(|a| a.classes.contains_key(name))
}

/// Files PromptImportFile handed out: File instance → its path.
#[derive(Default)]
struct Files(HashMap<Ref, PathBuf>);

fn files(lua: &Lua) -> mlua::AppDataRefMut<'_, Files> {
    if lua.app_data_ref::<Files>().is_none() {
        lua.set_app_data(Files::default());
    }
    lua.app_data_mut::<Files>().expect("files")
}

fn vector2(lua: &Lua, x: f32, y: f32) -> mlua::Result<Value> {
    Ok(Value::UserData(lua.create_userdata(rostudio_engine::ltypes::LVector2(glam::Vec2::new(x, y)))?))
}

pub fn call(lua: &Lua, class: &str, name: &str, this: Ref, args: &MultiValue) -> Option<mlua::Result<MultiValue>> {
    let r = match (class, name) {
        ("StudioService", "GetClassIcon") => (|| {
            let c = arg_string(args, 1)?;
            if !is_class(&c) {
                return Err(rt_err(format!("GetClassIcon: {c} is not a Roblox class.")));
            }
            let theme = super::theme::theme_name();
            let image = if has_icon(&c) {
                format!("rbxasset://studio_svg_textures/Shared/InsertableObjects/{theme}/Standard/{c}.png")
            } else {
                format!("rbxasset://studio_svg_textures/Shared/Placeholder/{theme}/Standard/Placeholder.png")
            };
            let t = lua.create_table()?;
            t.set("Image", image)?;
            t.set("ImageRectOffset", vector2(lua, 0.0, 0.0)?)?;
            t.set("ImageRectSize", vector2(lua, 16.0, 16.0)?)?;
            ret1(Value::Table(t))
        })(),
        ("StudioService", "GizmoRaycast") => gizmo_raycast(lua, args),
        ("File", "GetBinaryContents") => (|| {
            let path = files(lua).0.get(&this).cloned().ok_or_else(|| rt_err("File is no longer available"))?;
            let bytes = std::fs::read(&path).map_err(|e| rt_err(format!("Could not read {}: {e}", path.display())))?;
            ret1(Value::String(lua.create_string(&bytes)?))
        })(),
        ("File", "GetTemporaryId") => (|| {
            let path = files(lua).0.get(&this).cloned().ok_or_else(|| rt_err("File is no longer available"))?;
            // The file's bytes are served under the temporary id (images
            // and meshes a plugin previews with it).
            let id = format!("rbxtemp://{}", this_id(this));
            if let Ok(b) = std::fs::read(&path) {
                rostudio_core::assets::register_generated(&id, b);
            }
            ret1(lstr(lua, &id)?)
        })(),
        // A new, parentless Plugin object (Studio: ClassName Plugin, Name
        // "Instance", not the calling plugin; captures/misc2.txt).
        ("PluginManagerInterface" | "PluginManager", "CreatePlugin") => (|| {
            let r = world(lua)?.dm().dom.insert(Ref::none(), InstanceBuilder::new("Plugin").with_name("Instance"));
            ret1(inst_value(lua, r)?)
        })(),
        // Studio returns at once and opens its Asset Configuration window
        // for the selection (nothing with an empty selection).
        ("Plugin", "SaveSelectedToRoblox") => (|| {
            let first = {
                let w = world(lua)?;
                let d = w.d();
                let root = d.dom.root_ref();
                d.selection.iter().copied().find(|r| d.is_ancestor(root, *r)).and_then(|r| d.dom.get_by_ref(r).map(|i| i.name.clone()))
            };
            if let Some(name) = first {
                prompts::open(PromptKind::SaveToRoblox { name });
            }
            ret0()
        })(),
        ("PluginManagerInterface" | "PluginManager", "ExportPlace" | "ExportSelection") => (|| {
            prompts::open(PromptKind::Export { selection: name == "ExportSelection" });
            ret0()
        })(),
        _ => return None,
    };
    Some(r)
}

#[derive(Clone, Copy)]
struct SurfaceHit {
    dist: f32,
    normal: glam::Vec3,
}

impl SurfaceHit {
    fn keep_closer(current: Option<Self>, candidate: Self, max_dist: f32) -> Option<Self> {
        if candidate.dist < 0.0 || candidate.dist > max_dist {
            return current;
        }
        match current {
            Some(prev) if prev.dist <= candidate.dist => Some(prev),
            _ => Some(candidate),
        }
    }
}

fn intersect_sphere(ray: &rostudio_core::math::Ray, center: glam::Vec3, radius: f32) -> Option<SurfaceHit> {
    let delta = ray.origin - center;
    let half_b = delta.dot(ray.dir);
    let c = delta.length_squared() - radius * radius;
    let discriminant = half_b * half_b - c;
    if discriminant < 0.0 {
        return None;
    }
    let root = discriminant.sqrt();
    let dist = {
        let near = -half_b - root;
        let far = -half_b + root;
        if near >= 0.0 {
            near
        } else if far >= 0.0 {
            far
        } else {
            return None;
        }
    };
    let normal = (ray.at(dist) - center).normalize_or(glam::Vec3::Y);
    Some(SurfaceHit { dist, normal })
}

fn intersect_oriented_box(
    ray: &rostudio_core::math::Ray,
    frame: &rostudio_core::math::Xform,
    extents: glam::Vec3,
) -> Option<SurfaceHit> {
    let to_local = frame.rot.transpose();
    let local_o = to_local * (ray.origin - frame.pos);
    let local_d = to_local * ray.dir;
    let half = extents * 0.5;

    let mut t_enter = f32::NEG_INFINITY;
    let mut t_exit = f32::INFINITY;
    let mut enter_axis = 0usize;
    let mut enter_sign = 1.0f32;

    for axis in 0..3 {
        let dir_comp = local_d[axis];
        if dir_comp.abs() < 1e-8 {
            if local_o[axis] < -half[axis] || local_o[axis] > half[axis] {
                return None;
            }
            continue;
        }
        let inv_d = 1.0 / dir_comp;
        let slab_lo = (-half[axis] - local_o[axis]) * inv_d;
        let slab_hi = (half[axis] - local_o[axis]) * inv_d;
        let (near_t, far_t, sign) = if slab_lo <= slab_hi {
            (slab_lo, slab_hi, -1.0)
        } else {
            (slab_hi, slab_lo, 1.0)
        };
        if near_t > t_enter {
            t_enter = near_t;
            enter_axis = axis;
            enter_sign = sign;
        }
        t_exit = t_exit.min(far_t);
    }

    let dist = t_enter.max(0.0);
    if t_exit < dist {
        return None;
    }

    let local_normal = if t_enter < 0.0 {
        (-local_d).normalize_or(glam::Vec3::Y)
    } else {
        let mut n = glam::Vec3::ZERO;
        n[enter_axis] = enter_sign;
        n
    };
    Some(SurfaceHit {
        dist,
        normal: (frame.rot * local_normal).normalize_or(glam::Vec3::Y),
    })
}

fn intersect_hollow_cylinder_z(
    ray: &rostudio_core::math::Ray,
    frame: &rostudio_core::math::Xform,
    outer_radius: f32,
    inner_radius: f32,
    height: f32,
) -> Option<SurfaceHit> {
    if outer_radius <= 1e-5 || inner_radius >= outer_radius - 1e-5 {
        return None;
    }
    let to_local = frame.rot.transpose();
    let lo = to_local * (ray.origin - frame.pos);
    let ld = to_local * ray.dir;
    let half_h = height * 0.5;
    let mut closest: Option<SurfaceHit> = None;

    // Intersect outer wall (and inner bore if hollow) in the XY plane.
    let quad_a = ld.x * ld.x + ld.y * ld.y;
    let quad_b = 2.0 * (lo.x * ld.x + lo.y * ld.y);
    if quad_a > 1e-8 {
        let mut check_shell = |r_shell: f32, outward: f32| {
            let quad_c = lo.x * lo.x + lo.y * lo.y - r_shell * r_shell;
            let disc = quad_b * quad_b - 4.0 * quad_a * quad_c;
            if disc < 0.0 {
                return;
            }
            let sqrt_d = disc.sqrt();
            let inv_2a = 0.5 / quad_a;
            for t in [(-quad_b - sqrt_d) * inv_2a, (-quad_b + sqrt_d) * inv_2a] {
                if t < 0.0 {
                    continue;
                }
                let pt = lo + ld * t;
                if pt.z >= -half_h && pt.z <= half_h {
                    let radial = glam::Vec3::new(pt.x, pt.y, 0.0).normalize_or(glam::Vec3::X) * outward;
                    let world_n = (frame.rot * radial).normalize_or(glam::Vec3::Y);
                    closest = SurfaceHit::keep_closer(closest, SurfaceHit { dist: t, normal: world_n }, f32::INFINITY);
                }
            }
        };
        check_shell(outer_radius, 1.0);
        if inner_radius > 1e-4 {
            check_shell(inner_radius, -1.0);
        }
    }

    // Intersect top and bottom annular caps at z = ±half_h.
    if ld.z.abs() > 1e-8 {
        let outer_sq = outer_radius * outer_radius;
        let inner_sq = inner_radius * inner_radius;
        for (z_plane, z_sign) in [(-half_h, -1.0f32), (half_h, 1.0f32)] {
            let t = (z_plane - lo.z) / ld.z;
            if t < 0.0 {
                continue;
            }
            let pt = lo + ld * t;
            let r_sq = pt.x * pt.x + pt.y * pt.y;
            if r_sq <= outer_sq && r_sq >= inner_sq {
                let world_n = (frame.rot * glam::Vec3::new(0.0, 0.0, z_sign)).normalize_or(glam::Vec3::Y);
                closest = SurfaceHit::keep_closer(closest, SurfaceHit { dist: t, normal: world_n }, f32::INFINITY);
            }
        }
    }

    closest
}

fn adornee_frame_and_extents(
    doc: &rostudio_core::doc::Document,
    adornment_ref: Ref,
    inst: &rbx_dom_weak::Instance,
) -> Option<(rostudio_core::math::Xform, glam::Vec3)> {
    let target = match doc.prop(adornment_ref, "Adornee") {
        Some(Variant::Ref(a)) if doc.exists(a) => Some(a),
        _ => {
            let parent = inst.parent();
            doc.exists(parent).then_some(parent)
        }
    }?;
    let cls = doc.class_of(target)?;
    match cls.as_str() {
        "Terrain" => Some((
            rostudio_core::math::Xform {
                pos: glam::Vec3::ZERO,
                rot: glam::Mat3::IDENTITY,
            },
            glam::Vec3::ZERO,
        )),
        "Bone" => Some((rostudio_core::attachment::world(doc, target, true)?, glam::Vec3::ZERO)),
        c if rostudio_core::doc::is_a(c, "Attachment") => {
            Some((rostudio_core::attachment::world(doc, target, false)?, glam::Vec3::ZERO))
        }
        "Model" => {
            let mut min_pt = glam::Vec3::splat(f32::MAX);
            let mut max_pt = glam::Vec3::splat(f32::MIN);
            for child in doc.subtree(target) {
                if !doc.class_of(child).is_some_and(|c| rostudio_core::doc::is_a(&c, "BasePart")) {
                    continue;
                }
                if let (Some(Variant::CFrame(cf)), Some(Variant::Vector3(sz))) =
                    (doc.prop(child, "CFrame"), doc.prop(child, "Size"))
                {
                    let xf = rostudio_core::math::Xform::from_cframe(&cf);
                    let size = rostudio_core::math::v3(sz);
                    let half_ext = xf.rot.x_axis.abs() * (size.x * 0.5)
                        + xf.rot.y_axis.abs() * (size.y * 0.5)
                        + xf.rot.z_axis.abs() * (size.z * 0.5);
                    min_pt = min_pt.min(xf.pos - half_ext);
                    max_pt = max_pt.max(xf.pos + half_ext);
                }
            }
            if min_pt.x <= max_pt.x {
                Some((
                    rostudio_core::math::Xform {
                        pos: (min_pt + max_pt) * 0.5,
                        rot: glam::Mat3::IDENTITY,
                    },
                    max_pt - min_pt,
                ))
            } else {
                None
            }
        }
        _ => {
            let Variant::CFrame(cf) = doc.prop(target, "CFrame")? else {
                return None;
            };
            let xf = rostudio_core::math::Xform::from_cframe(&cf);
            let extents = match doc.prop(target, "Size") {
                Some(Variant::Vector3(v)) => rostudio_core::math::v3(v),
                _ => glam::Vec3::ZERO,
            };
            Some((xf, extents))
        }
    }
}

fn read_scalar_prop(doc: &rostudio_core::doc::Document, r: Ref, key: &str, default: f32) -> f32 {
    match doc.prop(r, key) {
        Some(Variant::Float32(v)) => v,
        Some(Variant::Float64(v)) => v as f32,
        Some(Variant::Int32(v)) => v as f32,
        _ => default,
    }
}

fn is_gizmo_adornment_class(cls: &str) -> bool {
    matches!(
        cls,
        "BoxHandleAdornment"
            | "SphereHandleAdornment"
            | "CylinderHandleAdornment"
            | "ConeHandleAdornment"
            | "LineHandleAdornment"
            | "ImageHandleAdornment"
            | "PyramidHandleAdornment"
            | "Handles"
            | "ArcHandles"
    )
}

fn test_adornment_hit(
    doc: &rostudio_core::doc::Document,
    ray: &rostudio_core::math::Ray,
    max_dist: f32,
    r: Ref,
    cls: &str,
    ad_xf: &rostudio_core::math::Xform,
    ad_size: glam::Vec3,
) -> Option<SurfaceHit> {
    match cls {
        "Handles" => {
            use rbx_dom_weak::types::Faces;
            let faces = match doc.prop(r, "Faces") {
                Some(Variant::Faces(f)) => f,
                _ => Faces::all(),
            };
            let mut best = None;
            for (flag, dir_local) in [
                (Faces::RIGHT, glam::Vec3::X),
                (Faces::LEFT, -glam::Vec3::X),
                (Faces::TOP, glam::Vec3::Y),
                (Faces::BOTTOM, -glam::Vec3::Y),
                (Faces::BACK, glam::Vec3::Z),
                (Faces::FRONT, -glam::Vec3::Z),
            ] {
                if !faces.contains(flag) {
                    continue;
                }
                let offset = (dir_local * ad_size).abs().max_element() * 0.5 + 2.0;
                if let Some(hit) = intersect_sphere(ray, ad_xf.apply(dir_local * offset), 0.55) {
                    best = SurfaceHit::keep_closer(best, hit, max_dist);
                }
            }
            best
        }
        "ArcHandles" => {
            use rbx_dom_weak::types::Axes;
            let ring_radius = (ad_size * 0.5).length() + 2.0;
            let axes = match doc.prop(r, "Axes") {
                Some(Variant::Axes(a)) => a,
                _ => Axes::all(),
            };
            let mut best = None;
            for (flag, axis_local) in [
                (Axes::X, glam::Vec3::X),
                (Axes::Y, glam::Vec3::Y),
                (Axes::Z, glam::Vec3::Z),
            ] {
                if !axes.contains(flag) {
                    continue;
                }
                let axis_world = (ad_xf.rot * axis_local).normalize_or(axis_local);
                if let Some(dist) = ray.hit_plane(ad_xf.pos, axis_world) {
                    let radial_err = ((ray.at(dist) - ad_xf.pos).length() - ring_radius).abs();
                    if radial_err <= 0.35 {
                        let normal = if axis_world.dot(ray.dir) > 0.0 {
                            -axis_world
                        } else {
                            axis_world
                        };
                        best = SurfaceHit::keep_closer(best, SurfaceHit { dist, normal }, max_dist);
                    }
                }
            }
            best
        }
        _ => {
            let rel_offset = match doc.prop(r, "SizeRelativeOffset") {
                Some(Variant::Vector3(v)) => rostudio_core::math::v3(v),
                _ => glam::Vec3::ZERO,
            };
            let local_cf = match doc.prop(r, "CFrame") {
                Some(Variant::CFrame(cf)) => rostudio_core::math::Xform::from_cframe(&cf),
                _ => rostudio_core::math::Xform {
                    pos: glam::Vec3::ZERO,
                    rot: glam::Mat3::IDENTITY,
                },
            };
            let anchor = rostudio_core::math::Xform {
                pos: ad_xf.apply(ad_size * rel_offset * 0.5),
                rot: ad_xf.rot,
            };
            let world_frame = rostudio_core::math::cf_mul(&anchor, &local_cf);
            match cls {
                "BoxHandleAdornment" => {
                    let sz = match doc.prop(r, "Size") {
                        Some(Variant::Vector3(v)) => rostudio_core::math::v3(v),
                        _ => glam::Vec3::ONE,
                    };
                    intersect_oriented_box(ray, &world_frame, sz)
                }
                "SphereHandleAdornment" => {
                    let radius = read_scalar_prop(doc, r, "Radius", 1.0).max(0.01);
                    intersect_sphere(ray, world_frame.pos, radius)
                }
                "CylinderHandleAdornment" => {
                    let outer_r = read_scalar_prop(doc, r, "Radius", 1.0).max(0.01);
                    let inner_r = read_scalar_prop(doc, r, "InnerRadius", 0.0).max(0.0);
                    let height = read_scalar_prop(doc, r, "Height", 1.0).max(0.01);
                    intersect_hollow_cylinder_z(ray, &world_frame, outer_r, inner_r, height)
                }
                "ConeHandleAdornment" => {
                    let radius = read_scalar_prop(doc, r, "Radius", 1.0).max(0.01);
                    let height = read_scalar_prop(doc, r, "Height", 2.0).max(0.01);
                    let center = rostudio_core::math::Xform {
                        pos: world_frame.apply(glam::Vec3::new(0.0, 0.0, -height * 0.5)),
                        rot: world_frame.rot,
                    };
                    intersect_oriented_box(ray, &center, glam::Vec3::new(radius * 2.0, radius * 2.0, height))
                }
                "LineHandleAdornment" => {
                    let length = read_scalar_prop(doc, r, "Length", 5.0).max(0.01);
                    let thickness = (read_scalar_prop(doc, r, "Thickness", 1.0) * 0.05).max(0.15);
                    let center = rostudio_core::math::Xform {
                        pos: world_frame.apply(glam::Vec3::new(0.0, 0.0, -length * 0.5)),
                        rot: world_frame.rot,
                    };
                    intersect_oriented_box(ray, &center, glam::Vec3::new(thickness, thickness, length))
                }
                "ImageHandleAdornment" => {
                    let sz = match doc.prop(r, "Size") {
                        Some(Variant::Vector2(v)) => glam::Vec3::new(v.x.max(0.01), v.y.max(0.01), 0.05),
                        _ => glam::Vec3::new(1.0, 1.0, 0.05),
                    };
                    intersect_oriented_box(ray, &world_frame, sz)
                }
                "PyramidHandleAdornment" => {
                    let size = read_scalar_prop(doc, r, "Size", 1.0).max(0.01);
                    let height = read_scalar_prop(doc, r, "Height", 1.0).max(0.01);
                    let center = rostudio_core::math::Xform {
                        pos: world_frame.apply(glam::Vec3::new(0.0, 0.0, -height * 0.5)),
                        rot: world_frame.rot,
                    };
                    intersect_oriented_box(ray, &center, glam::Vec3::new(size, size, height))
                }
                _ => None,
            }
        }
    }
}

fn gizmo_raycast(lua: &Lua, args: &MultiValue) -> mlua::Result<MultiValue> {
    require_args(args, 2)?;
    let origin = opt_ud::<rostudio_engine::ltypes::LVector3>(&argv(args, 1))
        .map(|v| v.0)
        .ok_or_else(|| rt_err("Unable to cast value to Vector3"))?;
    let direction = opt_ud::<rostudio_engine::ltypes::LVector3>(&argv(args, 2))
        .map(|v| v.0)
        .ok_or_else(|| rt_err("Unable to cast value to Vector3"))?;

    let max_dist = direction.length();
    if !origin.is_finite() || !max_dist.is_finite() || max_dist <= 1e-6 {
        return ret1(Value::Nil);
    }

    let ray = rostudio_core::math::Ray {
        origin,
        dir: direction / max_dist,
    };
    let ray_params = rostudio_engine::ltypes::raycast_params(&argv(args, 3));
    let filter_mode = ray_params.as_ref().map(|p| {
        let refs: Vec<Ref> = p.filter.iter().filter_map(opt_inst).collect();
        (refs, p.is_include())
    });

    let closest_match: Option<(Ref, SurfaceHit, String)> = {
        let w = world(lua)?;
        let doc = w.d();
        let root = doc.dom.root_ref();
        let mut best: Option<(Ref, SurfaceHit, String)> = None;

        for service_name in ["CoreGui", "Workspace"] {
            let Some(container) = doc.find_child(root, service_name) else {
                continue;
            };
            let mut worklist = vec![container];
            while let Some(node) = worklist.pop() {
                let Some(inst) = doc.dom.get_by_ref(node) else {
                    continue;
                };
                let cls = inst.class.as_str();
                if is_gizmo_adornment_class(cls) {
                    let is_visible = !matches!(doc.prop(node, "Visible"), Some(Variant::Bool(false)));
                    let passes_filter = match &filter_mode {
                        None => true,
                        Some((refs, include)) => {
                            let matched = refs.iter().any(|&f| node == f || doc.is_ancestor(f, node));
                            if *include { matched } else { !matched }
                        }
                    };
                    if is_visible && passes_filter {
                        if let Some((ad_xf, ad_size)) = adornee_frame_and_extents(doc, node, inst) {
                            if let Some(hit) = test_adornment_hit(doc, &ray, max_dist, node, cls, &ad_xf, ad_size) {
                                if hit.dist >= 0.0
                                    && hit.dist <= max_dist
                                    && best.as_ref().is_none_or(|(_, prev, _)| hit.dist < prev.dist)
                                {
                                    best = Some((node, hit, inst.name.clone()));
                                }
                            }
                        }
                    }
                }
                worklist.extend_from_slice(inst.children());
            }
        }
        best
    };

    let Some((hit_ref, hit, name)) = closest_match else {
        return ret1(Value::Nil);
    };
    let result = rostudio_engine::ltypes::LRaycastResult {
        instance: inst_value(lua, hit_ref)?,
        name,
        position: ray.at(hit.dist),
        normal: hit.normal,
        distance: hit.dist,
        material: rostudio_engine::ltypes::LEnumItem::from_name("Material", "Plastic"),
    };
    ret1(Value::UserData(lua.create_userdata(result)?))
}

/// PluginManager(): the DataModel's PluginManagerInterface (made on first
/// use, parentless, as Studio's: tostring and ClassName
/// "PluginManagerInterface").
pub fn plugin_manager(lua: &Lua) -> mlua::Result<Value> {
    #[derive(Default)]
    struct Pm(Option<Ref>);
    let have = lua.app_data_ref::<Pm>().and_then(|p| p.0);
    if let Some(r) = have.filter(|r| world(lua).is_ok_and(|w| w.d().exists(*r))) {
        return inst_value(lua, r);
    }
    let r = world(lua)?
        .dm()
        .dom
        .insert(Ref::none(), InstanceBuilder::new("PluginManagerInterface").with_name("PluginManagerInterface"));
    lua.set_app_data(Pm(Some(r)));
    inst_value(lua, r)
}

fn this_id(r: Ref) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    r.hash(&mut h);
    h.finish() & 0xffff_ffff
}

pub fn prop_get(lua: &Lua, r: Ref, class: &str, key: &str) -> mlua::Result<Option<Value>> {
    if class != "File" {
        return Ok(None);
    }
    Ok(match key {
        "Size" => {
            let path = files(lua).0.get(&r).cloned();
            let n = path.and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0);
            Some(Value::Number(n as f64))
        }
        _ => None,
    })
}

/// A File instance for a picked path (Name = the file name, as Studio's).
fn make_file(lua: &Lua, path: PathBuf) -> mlua::Result<Value> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let r = world(lua)?.dm().dom.insert(Ref::none(), InstanceBuilder::new("File").with_name(name));
    files(lua).0.insert(r, path);
    inst_value(lua, r)
}

fn filters(v: &Value) -> mlua::Result<Vec<String>> {
    match v {
        Value::Nil => Ok(Vec::new()),
        Value::Table(t) => {
            let mut out = Vec::new();
            for x in t.sequence_values::<Value>() {
                match x? {
                    Value::String(s) => out.push(s.to_string_lossy().trim_start_matches("*.").trim_start_matches('.').to_string()),
                    v => return Err(rt_err(format!("Unable to cast {} to string", v.type_name()))),
                }
            }
            Ok(out)
        }
        v => Err(rt_err(format!("Unable to cast {} to Array", v.type_name()))),
    }
}

/// `__svc_prompt_open(kind, ...)` → prompt id, or nil and the call's
/// immediate error (raised by the Luau side without a position, as Studio's).
fn prompt_open(lua: &Lua, (kind, a, b): (String, Value, Value)) -> mlua::Result<(Option<u64>, Option<String>)> {
    match prompt_open_inner(lua, (kind, a, b)) {
        Ok(id) => Ok((Some(id), None)),
        Err(e) => Ok((None, Some(rostudio_engine::runtime::describe_error(&e)))),
    }
}

fn prompt_open_inner(_lua: &Lua, (kind, a, b): (String, Value, Value)) -> mlua::Result<u64> {
    let k = match kind.as_str() {
        "ImportFile" | "ImportFiles" => PromptKind::ImportFile { filters: filters(&a)?, multi: kind == "ImportFiles" },
        "FbxRig" => PromptKind::Import3d { rig: true },
        "FbxAnimation" => {
            if opt_inst(&a).is_none() {
                return Err(rt_err("Argument 1 missing or nil"));
            }
            PromptKind::Import3d { rig: false }
        }
        "AssetId" => {
            let t = match &a {
                Value::Nil => return Err(rt_err("Argument 1 missing or nil")),
                Value::String(s) => s.to_string_lossy(),
                v => return Err(rt_err(format!("Unable to cast {} to string", v.type_name()))),
            };
            if rostudio_engine::ltypes::LEnumItem::from_name("AssetType", &t).is_none() {
                return Err(rt_err("Requested asset type is not supported."));
            }
            PromptKind::ExistingAssetId { asset_type: t }
        }
        "SaveSelection" => PromptKind::SaveSelection {
            name: match &a {
                Value::String(s) => s.to_string_lossy(),
                _ => String::new(),
            },
        },
        _ => return Err(rt_err("unknown prompt")),
    };
    let _ = b;
    Ok(prompts::open(k))
}

/// `__svc_prompt_poll(id, kind, a, b)` → (done, results…): the call's
/// return values once the dialog closed (`a`, `b`: the call's arguments).
fn prompt_poll(lua: &Lua, (id, kind, a_arg, extra): (u64, String, Value, Value)) -> mlua::Result<MultiValue> {
    let Some(a) = prompts::poll(id) else { return Ok(MultiValue::from_iter([Value::Boolean(false)])) };
    let done = Value::Boolean(true);
    let paths = match &a {
        Answer::Paths(p) => p.clone(),
        Answer::Text(t) => vec![PathBuf::from(t)],
        Answer::Cancel => Vec::new(),
    };
    let out: Vec<Value> = match kind.as_str() {
        "ImportFile" => match paths.into_iter().next() {
            Some(p) => vec![make_file(lua, p)?],
            None => vec![Value::Nil],
        },
        "ImportFiles" => {
            let t = lua.create_table()?;
            for (i, p) in paths.into_iter().enumerate() {
                t.raw_set(i + 1, make_file(lua, p)?)?;
            }
            vec![Value::Table(t)]
        }
        "FbxRig" | "FbxAnimation" => {
            let Some(p) = paths.into_iter().next() else {
                return Ok(MultiValue::from_iter([done, Value::Nil, lstr(lua, "No file selected")?]));
            };
            let res = if kind == "FbxRig" { import_3d(lua, &p, true, &extra) } else { import_anim(lua, &p, &a_arg, &extra) };
            match res {
                Ok(v) => vec![v],
                Err(e) => return Ok(MultiValue::from_iter([done, Value::Nil, lstr(lua, &e)?])),
            }
        }
        "AssetId" => {
            let n = match &a {
                Answer::Text(t) => t.trim().parse::<f64>().unwrap_or(0.0),
                _ => 0.0,
            };
            vec![Value::Number(n)]
        }
        "SaveSelection" => {
            if let Some(p) = paths.into_iter().next() {
                let sel: Vec<Ref> = world(lua)?.d().selection.clone();
                if let Err(e) = world(lua)?.d().save_selection_to(&sel, &p) {
                    world(lua)?.output.push((rostudio_core::log::Level::Error, format!("Save failed: {e}")));
                }
            }
            vec![Value::Boolean(true)]
        }
        _ => vec![Value::Nil],
    };
    let mut mv = MultiValue::from_iter([done, Value::Boolean(false)]);
    for v in out {
        mv.push_back(v);
    }
    Ok(mv)
}

/// ImportFbxAnimation: the file's animation as a KeyframeSequence in
/// Workspace (crates/rostudio-core/src/fbx_anim.rs, api_fbx_anim.rs). After the pick, a rig
/// that isn't a Model is refused (Studio, measured with a Part); any file
/// Studio can't read gives "Import failed".
fn import_anim(lua: &Lua, path: &std::path::Path, rig: &Value, is_r15: &Value) -> Result<Value, String> {
    let rig = opt_inst(rig).ok_or("Argument 1 missing or nil")?;
    let is_model = world(lua).map_err(|e| e.to_string())?.dm().dom.get_by_ref(rig).is_some_and(|i| i.class == "Model");
    if !is_model {
        return Err("A Model rig must be passed as the first argument".into());
    }
    let r15 = !matches!(is_r15, Value::Boolean(false));
    let bytes = std::fs::read(path).map_err(|_| rostudio_core::fbx_anim::IMPORT_FAILED.to_string())?;
    let clip = rostudio_core::fbx_anim::read(&bytes, r15)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let r = super::fbx_anim::build(lua, &clip, &stem, r15)?;
    let v = inst_value(lua, r).map_err(|e| e.to_string())?;
    // Into Workspace the way a plugin script's own write goes (no waypoint).
    let parent: mlua::Function = lua
        .load("local s = ... s.Parent = workspace")
        .set_name("=ImportFbxAnimation")
        .into_function()
        .map_err(|e| e.to_string())?;
    parent.call::<()>(v.clone()).map_err(|e| e.to_string())?;
    Ok(v)
}

/// ImportFbxRig: the file's meshes as a parentless Model (rostudio's FBX
/// importer, crates/rostudio-core/src/fbx.rs).
fn import_3d(lua: &Lua, path: &std::path::Path, rig: bool, _extra: &Value) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    if !rostudio_core::fbx::is_fbx(&bytes) {
        return Err("Unsupported file format".into());
    }
    if !rig {
        return Err("rostudio: ImportFbxRig reads rigs only".into());
    }
    let id = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish() >> 8
    };
    let r = rostudio_engine::runtime::ext::load_fbx(lua, id, &bytes).map_err(|e| e.to_string())?;
    if let Ok(mut w) = world(lua) {
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if let Some(i) = w.dm().dom.get_by_ref_mut(r) {
            i.name = name;
        }
    }
    inst_value(lua, r).map_err(|e| e.to_string())
}

pub const LUA_CODE: &str = r#"
local open, poll = ...
local M = __rs_lua_methods
local function ask(kind, a, b)
	local id, err = open(kind, a, b)
	if not id then error(err, 0) end
	while true do
		local r = table.pack(poll(id, kind, a, b))
		if r[1] then
			if r[2] == nil and r[3] ~= nil and r.n == 3 then error(r[3], 0) end
			return table.unpack(r, 3, r.n)
		end
		task.wait()
	end
end
local function pick(kind)
	return function(self, types) return ask(kind, types) end
end
M.PromptImportFile = pick("ImportFile")
M.PromptImportFileAsync = M.PromptImportFile
M.PromptImportFiles = pick("ImportFiles")
M.PromptImportFilesAsync = M.PromptImportFiles
M.ImportFbxRig = function(self, isR15) return ask("FbxRig", nil, isR15) end
M.ImportFbxRigAsync = M.ImportFbxRig
M.ImportFbxAnimation = function(self, rig, isR15) return ask("FbxAnimation", rig, isR15) end
M.ImportFbxAnimationAsync = M.ImportFbxAnimation
M.PromptForExistingAssetId = function(self, assetType) return ask("AssetId", assetType) end
M.PromptForExistingAssetIdAsync = M.PromptForExistingAssetId
M.PromptSaveSelection = function(self, name) return ask("SaveSelection", name) end
M.PromptSaveSelectionAsync = M.PromptSaveSelection
"#;

pub fn install(lua: &Lua) -> mlua::Result<()> {
    let open = lua.create_function(prompt_open)?;
    let poll = lua.create_function(prompt_poll)?;
    lua.load(LUA_CODE).set_name("=rostudio.plugin.prompts").call::<()>((open, poll))
}
