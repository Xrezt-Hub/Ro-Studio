//! Terrain's legacy cell API on smooth voxels, as Studio 0.705 maps it
//! (measured in an offline Studio):
//! - SetCell / SetCells write a full voxel of the CellMaterial's smooth
//!   material (Granite → Slate, Iron / Aluminum / Gold / CinderBlock /
//!   Cement → Concrete, WoodPlank / WoodLog → WoodPlanks, Gravel → Asphalt,
//!   MossyStone → Pavement, RedPlastic → Sandstone, BluePlastic → Ice,
//!   Empty → Air); the CellBlock sets the occupancy (Solid 1, the wedges ½,
//!   CornerWedge ⅓, InverseCornerWedge ⅔; reads 1 / 0.5 / 0.336 / 0.668);
//!   the orientation is ignored. SetCells' Region3int16 is inclusive.
//! - GetCell maps back (Slate → Granite, Concrete → Cement, WoodPlanks →
//!   WoodPlank, Pavement → MossyStone, Sandstone → RedPlastic, Ice →
//!   BluePlastic, Water → Water, Air → Empty, anything else → Grass) and
//!   always answers block Solid, orientation NegZ.
//! - SetWaterCell writes a full Water voxel; GetWaterCell answers (is
//!   water, WaterForce.None, WaterDirection.NegX) — force and direction
//!   aren't kept by smooth terrain.
//! - CountCells = non-Air voxels. AutowedgeCell is false and AutowedgeCells
//!   does nothing (smooth terrain has no wedges to add).
//! - Material slots 0…63: 0…22 are the smooth materials (variant "", the
//!   terrain's MaterialColors), 23…63 empty; slots 0 / 1 (Air, Water) can't
//!   be set or reset; others take a terrain material, a variant name and a
//!   colour. Messages are Studio's.
//! - Read / Write / Modify / Iterate / ClearVoxelsAsync_beta: Studio
//!   refuses them all ("Beta is not enabled", before any argument check),
//!   so their operation objects (TerrainIterate/Modify/WriteOperation) are
//!   never reached by a script.

use std::cell::RefCell;
use std::collections::HashMap;

use mlua::{Lua, MultiValue, Value};
use rbx_dom_weak::types::Ref;

use super::util::*;
use crate::ltypes::*;
use crate::runtime::*;
use rostudio_core::terrain::{self, Voxels};

const CELL_TO_SMOOTH: &[(&str, &str)] = &[
    ("Empty", "Air"),
    ("Grass", "Grass"),
    ("Sand", "Sand"),
    ("Brick", "Brick"),
    ("Granite", "Slate"),
    ("Asphalt", "Asphalt"),
    ("Iron", "Concrete"),
    ("Aluminum", "Concrete"),
    ("Gold", "Concrete"),
    ("WoodPlank", "WoodPlanks"),
    ("WoodLog", "WoodPlanks"),
    ("Gravel", "Asphalt"),
    ("CinderBlock", "Concrete"),
    ("MossyStone", "Pavement"),
    ("Cement", "Concrete"),
    ("RedPlastic", "Sandstone"),
    ("BluePlastic", "Ice"),
    ("Water", "Water"),
];

const SMOOTH_TO_CELL: &[(&str, &str)] = &[
    ("Air", "Empty"),
    ("Grass", "Grass"),
    ("Sand", "Sand"),
    ("Brick", "Brick"),
    ("Slate", "Granite"),
    ("Asphalt", "Asphalt"),
    ("Concrete", "Cement"),
    ("WoodPlanks", "WoodPlank"),
    ("Pavement", "MossyStone"),
    ("Sandstone", "RedPlastic"),
    ("Ice", "BluePlastic"),
    ("Water", "Water"),
];

/// CellBlock → stored share (bytes 255 / 127 / 85 / 170, as Studio's).
fn block_share(b: u32) -> f32 {
    match b {
        1 | 4 => 127.0 / 255.0,
        2 => 85.0 / 255.0,
        3 => 170.0 / 255.0,
        _ => 1.0,
    }
}

thread_local! {
    /// (document id, terrain) → slot → (material, variant, colour).
    static SLOTS: RefCell<HashMap<(u64, Ref), HashMap<i64, (u8, String, [f32; 3])>>> = RefCell::new(HashMap::new());
}

/// Holds a terrain voxel grid borrowed for a single API call, tracking whether
/// it already came from a pending edit buffer so read-only queries never mark
/// SmoothGrid dirty.
struct VoxelAccess {
    voxels: Voxels,
    was_pending: bool,
}

impl VoxelAccess {
    fn open(lua: &Lua, this: Ref) -> mlua::Result<Self> {
        let mut w = world(lua)?;
        if let Some((owner, grid)) = w.terrain_edit.take() {
            if owner == this {
                return Ok(Self { voxels: grid, was_pending: true });
            }
            w.terrain_edit = Some((owner, grid));
        }
        let grid = match Voxels::from_dom(&w.d().dom) {
            Some(Ok(g)) => g,
            _ => Voxels::empty(),
        };
        Ok(Self { voxels: grid, was_pending: false })
    }

    fn commit(self, lua: &Lua, this: Ref) -> mlua::Result<()> {
        world(lua)?.terrain_edit = Some((this, self.voxels));
        Ok(())
    }

    fn release_read(self, lua: &Lua, this: Ref) -> mlua::Result<()> {
        if self.was_pending {
            world(lua)?.terrain_edit = Some((this, self.voxels));
        }
        Ok(())
    }
}

/// Reads three integer voxel coordinates (args 1..=3) on the stack, reporting
/// the highest missing argument index when any coordinate is absent.
fn read_cell_xyz(args: &MultiValue) -> mlua::Result<[i32; 3]> {
    let mut coords = [0i32; 3];
    for idx in (1..=3).rev() {
        match num_arg(args, idx) {
            Some(n) => coords[idx - 1] = n as i32,
            None => return Err(missing(idx)),
        }
    }
    Ok(coords)
}

fn cell_material(lua: &Lua, m: u8) -> mlua::Result<Value> {
    let smooth = terrain::material_name(m);
    let cell = SMOOTH_TO_CELL.iter().find(|(s, _)| *s == smooth).map(|(_, c)| *c).unwrap_or("Grass");
    enum_item(lua, "CellMaterial", cell)
}

pub fn call(lua: &Lua, name: &str, this: Ref, class: &str, args: &MultiValue) -> Option<mlua::Result<MultiValue>> {
    if class == "TerrainRegion" {
        return match name {
            "ApplyTransform" | "ApplyTransformSubregion" => Some(region_transform_call(lua, name, this, args)),
            _ => None,
        };
    }
    if class != "Terrain" {
        return None;
    }
    Some(match name {
        "GetCell" => (|| {
            let [cx, cy, cz] = read_cell_xyz(args)?;
            let access = VoxelAccess::open(lua, this)?;
            let (m, _) = access.voxels.get(cx, cy, cz);
            access.release_read(lua, this)?;
            Ok(MultiValue::from_iter([
                cell_material(lua, m)?,
                enum_item(lua, "CellBlock", "Solid")?,
                enum_item(lua, "CellOrientation", "NegZ")?,
            ]))
        })(),
        "GetWaterCell" => (|| {
            let [cx, cy, cz] = read_cell_xyz(args)?;
            let access = VoxelAccess::open(lua, this)?;
            let (m, _) = access.voxels.get(cx, cy, cz);
            access.release_read(lua, this)?;
            Ok(MultiValue::from_iter([
                Value::Boolean(terrain::is_water(m)),
                enum_item(lua, "WaterForce", "None")?,
                enum_item(lua, "WaterDirection", "NegX")?,
            ]))
        })(),
        "SetWaterCell" => (|| {
            if arg(args, 5).is_nil() {
                return Err(missing(5));
            }
            if arg(args, 4).is_nil() {
                return Err(missing(4));
            }
            let xyz = read_cell_xyz(args)?;
            let mut access = VoxelAccess::open(lua, this)?;
            access.voxels.set(xyz, terrain::WATER, 1.0);
            access.commit(lua, this)?;
            none()
        })(),
        "SetCell" => (|| {
            for i in (4..=6).rev() {
                if arg(args, i).is_nil() {
                    return Err(missing(i));
                }
            }
            let xyz = read_cell_xyz(args)?;
            let cm = enum_of(&arg(args, 4), "CellMaterial").ok_or_else(|| rt_err("Unable to cast value to CellMaterial"))?;
            let block = enum_of(&arg(args, 5), "CellBlock").unwrap_or(0);
            let mut access = VoxelAccess::open(lua, this)?;
            access.voxels.set(xyz, smooth_of(cm), block_share(block));
            access.commit(lua, this)?;
            none()
        })(),
        "SetCells" => (|| {
            for i in (1..=4).rev() {
                if arg(args, i).is_nil() {
                    return Err(missing(i));
                }
            }
            let reg = ud::<LRegion3int16>(&arg(args, 1)).ok_or_else(|| rt_err("Unable to cast value to Region3int16"))?;
            let cm = enum_of(&arg(args, 2), "CellMaterial").ok_or_else(|| rt_err("Unable to cast value to CellMaterial"))?;
            let block = enum_of(&arg(args, 3), "CellBlock").unwrap_or(0);
            let mat = smooth_of(cm);
            let occ = block_share(block);
            let (min_c, max_c) = (reg.min.0, reg.max.0);
            let mut access = VoxelAccess::open(lua, this)?;
            let stream = (min_c[1]..=max_c[1]).flat_map(move |y| {
                (min_c[2]..=max_c[2]).flat_map(move |z| {
                    (min_c[0]..=max_c[0]).map(move |x| ([x as i32, y as i32, z as i32], mat, occ))
                })
            });
            access.voxels.set_many(stream);
            access.commit(lua, this)?;
            none()
        })(),
        "CountCells" => (|| {
            let access = VoxelAccess::open(lua, this)?;
            let n = access.voxels.count();
            access.release_read(lua, this)?;
            one(Value::Number(n as f64))
        })(),
        "AutowedgeCell" => (|| {
            read_cell_xyz(args)?;
            one(Value::Boolean(false))
        })(),
        "AutowedgeCells" => {
            if arg(args, 1).is_nil() { Err(missing(1)) } else { none() }
        }
        "GetMaterialSlot" | "SetMaterialSlot" | "ResetMaterialSlot" => slot_call(lua, name, this, args),
        "IsMaterialSlotInvalid" => (|| {
            let i = num_arg(args, 1).ok_or_else(|| missing(1))? as i64;
            one(Value::Boolean(!(0..64).contains(&i)))
        })(),
        "CanSmoothVoxelsBeUpgraded" => one(Value::Boolean(false)),
        "GetTerrainWireframe" => (|| {
            let _cf = ud::<LCFrame>(&arg(args, 1)).ok_or_else(|| rt_err("Terrain:GetTerrainWireframe: CFrame expected"))?;
            let _sz = vec3_arg(args, 2)?;
            one(Value::Table(lua.create_table()?))
        })(),
        "GenerateWaterFlowMap" | "ResetWaterFlowMap" => none(),
        "ReplaceMaterialInTransform"
        | "ReplaceMaterialInTransformSubregion"
        | "ReplaceMaterialInTransformSubregionSlot"
        | "SetMaterialInTransform"
        | "SetMaterialInTransformSubregion"
        | "SetMaterialInTransformSubregionSlot" => transform_material_call(lua, name, this, args),
        "FillBallSlot" | "FillBlockSlot" | "FillCylinderSlot" | "FillRegionSlot" | "FillWedgeSlot" => {
            fill_slot_call(lua, name, this, args)
        }
        "SmoothRegion" | "SmoothRegionMaterialSlots" => smooth_region_call(lua, name, this, args),
        "ReadVoxelsAsync_beta" | "WriteVoxelsAsync_beta" | "ModifyVoxelsAsync_beta" | "IterateVoxelsAsync_beta"
        | "ClearVoxelsAsync_beta" => Err(rt_err("Beta is not enabled")),
        _ => return None,
    })
}

fn region_transform_call(lua: &Lua, name: &str, this: Ref, args: &MultiValue) -> mlua::Result<MultiValue> {
    let rot = ud::<LCFrame>(&arg(args, 1))
        .ok_or_else(|| rt_err(format!("TerrainRegion:{name}: CFrame expected")))?
        .0
        .rot;
    let size = vec3_arg(args, 2)?;
    let sub = if name == "ApplyTransformSubregion" {
        let rg = ud::<LRegion3int16>(&arg(args, 3))
            .ok_or_else(|| rt_err("TerrainRegion:ApplyTransformSubregion: Region3int16 expected"))?;
        Some((rg.min.0.map(i32::from), rg.max.0.map(i32::from)))
    } else {
        None
    };
    let src = {
        let w = world(lua)?;
        let d = w.d();
        let ext = |k: &str| match d.prop(this, k) {
            Some(rbx_dom_weak::types::Variant::Vector3int16(v)) => [v.x as i32, v.y as i32, v.z as i32],
            _ => [0; 3],
        };
        let (min, max) = (ext("ExtentsMin"), ext("ExtentsMax"));
        let grid = match d.prop(this, "SmoothGrid") {
            Some(rbx_dom_weak::types::Variant::BinaryString(b)) => AsRef::<[u8]>::as_ref(&b).to_vec(),
            _ => Vec::new(),
        };
        rostudio_core::terrain_region::Region::from_smooth_grid(&grid, min, max)
            .map_err(|e| rt_err(format!("TerrainRegion:{name}: {e}")))?
    };
    let out = src.apply_transform(rot, size, sub);
    let v3 = |c: [i32; 3]| {
        rbx_dom_weak::types::Variant::Vector3int16(rbx_dom_weak::types::Vector3int16::new(
            c[0] as i16,
            c[1] as i16,
            c[2] as i16,
        ))
    };
    let max_ext = [0, 1, 2].map(|k| out.size[k] - 1);
    let grid_bytes = out.to_smooth_grid([0; 3]);
    if name == "ApplyTransformSubregion" {
        let r = {
            let mut w = world(lua)?;
            let r = w.dm().dom.insert(
                Ref::none(),
                rbx_dom_weak::InstanceBuilder::new("TerrainRegion").with_name("TerrainRegion"),
            );
            w.orphans.insert(r);
            if let Some(i) = w.dm().dom.get_by_ref_mut(r) {
                i.properties.insert(rbx_dom_weak::ustr("ExtentsMin"), v3([0; 3]));
                i.properties.insert(rbx_dom_weak::ustr("ExtentsMax"), v3(max_ext));
                i.properties.insert(rbx_dom_weak::ustr("SmoothGrid"), rbx_dom_weak::types::Variant::BinaryString(grid_bytes.into()));
            }
            r
        };
        one(inst_value(lua, r)?)
    } else {
        let mut w = world(lua)?;
        if let Some(i) = w.dm().dom.get_by_ref_mut(this) {
            i.properties.insert(rbx_dom_weak::ustr("ExtentsMin"), v3([0; 3]));
            i.properties.insert(rbx_dom_weak::ustr("ExtentsMax"), v3(max_ext));
            i.properties.insert(rbx_dom_weak::ustr("SmoothGrid"), rbx_dom_weak::types::Variant::BinaryString(grid_bytes.into()));
        }
        none()
    }
}

fn slot_to_mat(lua: &Lua, this: Ref, slot: i64) -> mlua::Result<u8> {
    let doc_id = world(lua)?.d().id;
    let custom = SLOTS.with(|s| s.borrow().get(&(doc_id, this)).and_then(|m| m.get(&slot)).map(|x| x.0));
    Ok(custom.unwrap_or_else(|| if (0..23).contains(&slot) { slot as u8 } else { terrain::material_index("Grass").unwrap_or(2) }))
}

fn mat_from_arg(v: &Value) -> mlua::Result<u8> {
    let e = ud::<LEnumItem>(v)
        .filter(|e| e.enum_type == "Material")
        .ok_or_else(|| rt_err("Unable to cast value to Material"))?;
    Ok(terrain::material_index(&e.name).unwrap_or(0))
}

fn subregion_bounds(v: &Value) -> Option<([i32; 3], [i32; 3])> {
    if let Some(r) = ud::<LRegion3int16>(v) {
        return Some((r.min.0.map(i32::from), r.max.0.map(i32::from)));
    }
    if let Some(r) = ud::<LRegion3>(v) {
        let lo = (r.min / terrain::VOXEL).floor().as_ivec3().to_array();
        let hi = ((r.max / terrain::VOXEL).ceil().as_ivec3() - glam::IVec3::ONE).to_array();
        return Some((lo, hi));
    }
    None
}

fn transform_material_call(lua: &Lua, name: &str, this: Ref, args: &MultiValue) -> mlua::Result<MultiValue> {
    let xf = ud::<LCFrame>(&arg(args, 1)).ok_or_else(|| rt_err(format!("Terrain:{name}: CFrame expected")))?.0;
    let h = vec3_arg(args, 2)?.abs() * 0.5;
    let (src_mat, dst_mat, sub) = match name {
        "ReplaceMaterialInTransform" => (Some(mat_from_arg(&arg(args, 3))?), mat_from_arg(&arg(args, 4))?, None),
        "ReplaceMaterialInTransformSubregion" => (
            Some(mat_from_arg(&arg(args, 3))?),
            mat_from_arg(&arg(args, 4))?,
            subregion_bounds(&arg(args, 5)),
        ),
        "ReplaceMaterialInTransformSubregionSlot" => (
            Some(slot_to_mat(lua, this, num_arg(args, 3).unwrap_or(0.0) as i64)?),
            slot_to_mat(lua, this, num_arg(args, 4).unwrap_or(2.0) as i64)?,
            subregion_bounds(&arg(args, 5)),
        ),
        "SetMaterialInTransform" => (None, mat_from_arg(&arg(args, 3))?, None),
        "SetMaterialInTransformSubregion" => (None, mat_from_arg(&arg(args, 3))?, subregion_bounds(&arg(args, 4))),
        _ => (
            None,
            slot_to_mat(lua, this, num_arg(args, 3).unwrap_or(2.0) as i64)?,
            subregion_bounds(&arg(args, 4)),
        ),
    };
    let e = xf.rot.x_axis.abs() * h.x + xf.rot.y_axis.abs() * h.y + xf.rot.z_axis.abs() * h.z;
    let base_lo = ((xf.pos - e) / terrain::VOXEL).floor().as_ivec3().to_array();
    let base_hi = ((xf.pos + e) / terrain::VOXEL).ceil().as_ivec3().to_array();
    let (lo, hi) = if let Some((rlo, rhi)) = sub {
        // SetMaterialInTransformSubregion / ReplaceMaterialInTransformSubregion take
        // `targetRegion` as a half-open Region3int16 voxel offset from the transform's
        // minimum bounding cell (TerrainEditor's CreateSubregions tiles [0..size/4]).
        (
            [0, 1, 2].map(|k| base_lo[k] + rlo[k]),
            [0, 1, 2].map(|k| (base_lo[k] + rhi[k] - 1).min(base_hi[k])),
        )
    } else {
        (base_lo, base_hi)
    };
    let mut access = VoxelAccess::open(lua, this)?;
    let inv_rot = xf.rot.transpose();
    let bounds = h + glam::Vec3::splat(1e-3);
    let dst_fill_occ = if dst_mat == 0 { 0.0 } else { 1.0 };
    let mut pending_edits = Vec::new();
    {
        let grid_read = access.voxels.sampler();
        for vy in lo[1]..=hi[1] {
            for vz in lo[2]..=hi[2] {
                for vx in lo[0]..=hi[0] {
                    let center = glam::Vec3::from(terrain::voxel_center([vx, vy, vz]));
                    let rel = (inv_rot * (center - xf.pos)).abs();
                    if rel.x > bounds.x || rel.y > bounds.y || rel.z > bounds.z {
                        continue;
                    }
                    let (cur_mat, cur_occ) = grid_read.get(vx, vy, vz);
                    let next_occ = match src_mat {
                        None => dst_fill_occ,
                        Some(0) if cur_mat == 0 || cur_occ <= 0.0 => dst_fill_occ,
                        Some(target) if target != 0 && cur_mat == target && cur_occ > 0.0 => {
                            if dst_mat == 0 { 0.0 } else { cur_occ }
                        }
                        _ => continue,
                    };
                    pending_edits.push(([vx, vy, vz], dst_mat, next_occ));
                }
            }
        }
    }
    if pending_edits.is_empty() {
        access.release_read(lua, this)?;
    } else {
        access.voxels.edit(pending_edits);
        access.commit(lua, this)?;
    }
    none()
}

fn fill_slot_call(lua: &Lua, name: &str, this: Ref, args: &MultiValue) -> mlua::Result<MultiValue> {
    let mut access = VoxelAccess::open(lua, this)?;
    match name {
        "FillBallSlot" => {
            let center = vec3_arg(args, 1)?;
            let radius = num_arg(args, 2).ok_or_else(|| missing(2))?.abs() as f32;
            let mat = slot_to_mat(lua, this, num_arg(args, 3).unwrap_or(2.0) as i64)?;
            let lo = (center - glam::Vec3::splat(radius)).to_array();
            let hi = (center + glam::Vec3::splat(radius)).to_array();
            access.voxels.fill(lo, hi, mat, |c| glam::Vec3::from(c).distance(center) - radius);
        }
        "FillBlockSlot" | "FillWedgeSlot" => {
            let xf = ud::<LCFrame>(&arg(args, 1)).ok_or_else(|| rt_err(format!("Terrain:{name}: CFrame expected")))?.0;
            let half = vec3_arg(args, 2)?.abs() * 0.5;
            let mat = slot_to_mat(lua, this, num_arg(args, 3).unwrap_or(2.0) as i64)?;
            let extent = xf.rot.x_axis.abs() * half.x + xf.rot.y_axis.abs() * half.y + xf.rot.z_axis.abs() * half.z;
            let inv_rot = xf.rot.transpose();
            let is_wedge = name == "FillWedgeSlot";
            let slope_normal = glam::Vec3::new(0.0, half.z, -half.y).normalize_or_zero();
            access.voxels.fill((xf.pos - extent).to_array(), (xf.pos + extent).to_array(), mat, |c| {
                let local = inv_rot * (glam::Vec3::from(c) - xf.pos);
                let delta = local.abs() - half;
                let box_sdf = delta.max(glam::Vec3::ZERO).length() + delta.max_element().min(0.0);
                if is_wedge { box_sdf.max(slope_normal.dot(local)) } else { box_sdf }
            });
        }
        "FillCylinderSlot" => {
            let xf = ud::<LCFrame>(&arg(args, 1)).ok_or_else(|| rt_err("Terrain:FillCylinderSlot: CFrame expected"))?.0;
            let height = num_arg(args, 2).ok_or_else(|| missing(2))?.abs() as f32;
            let radius = num_arg(args, 3).ok_or_else(|| missing(3))?.abs() as f32;
            let mat = slot_to_mat(lua, this, num_arg(args, 4).unwrap_or(2.0) as i64)?;
            let half_y = height * 0.5;
            let half = glam::Vec3::new(radius, half_y, radius);
            let extent = xf.rot.x_axis.abs() * half.x + xf.rot.y_axis.abs() * half.y + xf.rot.z_axis.abs() * half.z;
            let inv_rot = xf.rot.transpose();
            access.voxels.fill((xf.pos - extent).to_array(), (xf.pos + extent).to_array(), mat, |c| {
                let local = inv_rot * (glam::Vec3::from(c) - xf.pos);
                let radial = glam::Vec2::new(local.x, local.z).length() - radius;
                let q = glam::Vec2::new(radial, local.y.abs() - half_y);
                q.max(glam::Vec2::ZERO).length() + q.max_element().min(0.0)
            });
        }
        "FillRegionSlot" => {
            let rg = ud::<LRegion3>(&arg(args, 1)).ok_or_else(|| rt_err("Terrain:FillRegionSlot: Region3 expected"))?;
            let mat = slot_to_mat(lua, this, num_arg(args, 3).unwrap_or(2.0) as i64)?;
            let (lo, hi) = (rg.min, rg.max);
            access.voxels.fill(lo.to_array(), hi.to_array(), mat, |c| {
                let pt = glam::Vec3::from(c);
                if pt.cmpge(lo).all() && pt.cmple(hi).all() { -terrain::VOXEL } else { terrain::VOXEL }
            });
        }
        _ => {}
    }
    access.commit(lua, this)?;
    none()
}

fn smooth_region_call(lua: &Lua, name: &str, this: Ref, args: &MultiValue) -> mlua::Result<MultiValue> {
    let rg = ud::<LRegion3>(&arg(args, 1)).ok_or_else(|| rt_err(format!("Terrain:{name}: Region3 expected")))?;
    let strength = (num_arg(args, 3).unwrap_or(0.5) as f32).clamp(0.0, 1.0);
    let a = (rg.min / terrain::VOXEL).round().as_ivec3().to_array();
    let b = (rg.max / terrain::VOXEL).round().as_ivec3().to_array();
    let dims = [0, 1, 2].map(|k| (b[k] - a[k]).max(0) as usize);
    let access = VoxelAccess::open(lua, this)?;
    let mats = lua.create_table_with_capacity(dims[0], 1)?;
    let occs = lua.create_table_with_capacity(dims[0], 1)?;
    let size = LVector3(glam::Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32)).into_value();
    mats.set("Size", size.clone())?;
    occs.set("Size", size)?;
    let use_slots = name == "SmoothRegionMaterialSlots";
    let (sx, sy, sz) = (dims[0] + 2, dims[1] + 2, dims[2] + 2);
    let volume: Vec<(u8, f32)> = if dims.iter().all(|&d| d > 0) {
        let mut grid = vec![(0u8, 0.0f32); sx * sy * sz];
        let reader = access.voxels.sampler();
        for y in 0..sy {
            let wy = a[1] + y as i32 - 1;
            for z in 0..sz {
                let wz = a[2] + z as i32 - 1;
                let base = (y * sz + z) * sx;
                for x in 0..sx {
                    grid[base + x] = reader.get(a[0] + x as i32 - 1, wy, wz);
                }
            }
        }
        grid
    } else {
        Vec::new()
    };
    let mut enum_cache: HashMap<u8, Value> = HashMap::new();
    for ix in 0..dims[0] {
        let mx = lua.create_table_with_capacity(dims[1], 0)?;
        let ox = lua.create_table_with_capacity(dims[1], 0)?;
        for iy in 0..dims[1] {
            let my = lua.create_table_with_capacity(dims[2], 0)?;
            let oy = lua.create_table_with_capacity(dims[2], 0)?;
            for iz in 0..dims[2] {
                let (m0, o0) = volume[((iy + 1) * sz + (iz + 1)) * sx + (ix + 1)];
                let mut neighbor_occ = 0.0f32;
                let mut chosen_mat = m0;
                for dy in 0..3usize {
                    let y_off = (iy + dy) * sz;
                    for dz in 0..3usize {
                        let row = (y_off + iz + dz) * sx + ix;
                        for dx in 0..3usize {
                            let (mn, on) = volume[row + dx];
                            neighbor_occ += on;
                            if chosen_mat == 0 && mn != 0 && on > 0.0 {
                                chosen_mat = mn;
                            }
                        }
                    }
                }
                let occ = (o0 + (neighbor_occ / 27.0 - o0) * strength).clamp(0.0, 1.0);
                let out_mat = if occ <= 0.0 { 0 } else { chosen_mat };
                if use_slots {
                    my.set(iz + 1, out_mat as i64)?;
                } else {
                    let val = if let Some(cached) = enum_cache.get(&out_mat) {
                        cached.clone()
                    } else {
                        let created = enum_item(lua, "Material", terrain::material_name(out_mat))?;
                        enum_cache.insert(out_mat, created.clone());
                        created
                    };
                    my.set(iz + 1, val)?;
                }
                oy.set(iz + 1, occ as f64)?;
            }
            mx.set(iy + 1, my)?;
            ox.set(iy + 1, oy)?;
        }
        mats.set(ix + 1, mx)?;
        occs.set(ix + 1, ox)?;
    }
    drop(volume);
    access.release_read(lua, this)?;
    Ok(MultiValue::from_iter([Value::Table(mats), Value::Table(occs)]))
}

/// The smooth material index a CellMaterial value writes.
fn smooth_of(cm: u32) -> u8 {
    LEnumItem::from_value("CellMaterial", cm)
        .and_then(|e| CELL_TO_SMOOTH.iter().find(|(c, _)| *c == e.name).map(|(_, s)| *s))
        .and_then(terrain::material_index)
        .unwrap_or(0)
}

fn slot_call(lua: &Lua, name: &str, this: Ref, args: &MultiValue) -> mlua::Result<MultiValue> {
    let i = match arg(args, 1) {
        Value::Nil => return Err(missing(1)),
        v => crate::ltypes::num(&v).ok_or_else(|| {
            let what = ud::<LEnumItem>(&v).map(|e| e.enum_type).unwrap_or_else(|| v.type_name().to_string());
            rt_err(format!("Unable to cast {what} to int"))
        })? as i64,
    };
    if !(0..64).contains(&i) {
        return Err(rt_err("slotIndex is out of range"));
    }
    let doc_id = world(lua)?.d().id;
    match name {
        "GetMaterialSlot" => {
            let set = SLOTS.with(|s| s.borrow().get(&(doc_id, this)).and_then(|m| m.get(&i)).cloned());
            let (m, variant, color) = match set {
                Some(x) => x,
                None if i < 23 => {
                    let m = i as u8;
                    // Terrain.MaterialColors (as GetMaterialColor reads it).
                    let color = if m < 2 {
                        [0.0; 3]
                    } else {
                        let w = world(lua)?;
                        let rgb = match w
                            .d()
                            .prop(this, "MaterialColors")
                            .as_ref()
                            .and_then(rostudio_core::terrain_mat::material_colors_bytes)
                        {
                            Some(b) => [b[m as usize * 3], b[m as usize * 3 + 1], b[m as usize * 3 + 2]],
                            None => terrain::material_color(m),
                        };
                        rgb.map(|x| x as f32 / 255.0)
                    };
                    (m, String::new(), color)
                }
                None => return none(),
            };
            Ok(MultiValue::from_iter([
                enum_item(lua, "Material", terrain::material_name(m))?,
                Value::String(lua.create_string(&variant)?),
                Value::UserData(lua.create_userdata(LColor3(color))?),
            ]))
        }
        "SetMaterialSlot" => {
            for k in (2..=4).rev() {
                if arg(args, k).is_nil() {
                    return Err(missing(k));
                }
            }
            if i < 2 {
                return Err(rt_err("Air and water slots cannot be set"));
            }
            let mat = ud::<LEnumItem>(&arg(args, 2))
                .filter(|e| e.enum_type == "Material")
                .ok_or_else(|| rt_err("Unable to cast value to Material"))?;
            let m = terrain::material_index(&mat.name)
                .filter(|m| *m >= 2)
                .ok_or_else(|| rt_err("baseMaterial is not a terrain material"))?;
            let variant = match arg(args, 3) {
                Value::String(s) => s.to_str()?.to_string(),
                v => return Err(rt_err(format!("Unable to cast {} to string", v.type_name()))),
            };
            let color = ud::<LColor3>(&arg(args, 4)).ok_or_else(|| rt_err("Unable to cast value to Color3"))?.0;
            SLOTS.with(|s| s.borrow_mut().entry((doc_id, this)).or_default().insert(i, (m, variant, color)));
            none()
        }
        _ => {
            if i < 2 {
                return Err(rt_err("Air and water slots cannot be reset"));
            }
            SLOTS.with(|s| {
                if let Some(m) = s.borrow_mut().get_mut(&(doc_id, this)) {
                    m.remove(&i);
                }
            });
            none()
        }
    }
}

pub(super) fn clear_doc(doc_id: u64) {
    SLOTS.with(|m| m.borrow_mut().retain(|(d, _), _| *d != doc_id));
}
