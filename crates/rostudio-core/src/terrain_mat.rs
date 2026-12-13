//! Terrain material table, color recoloring, MaterialService overrides, and
//! bounded zstd/magic-header decompression helpers for terrain material data.

use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;

/// Studs per terrain voxel (`tiling` in the material table is specified per voxel).
pub const VOXEL_STUDS: f32 = 4.0;

/// Emissive intensity for `CrackedLava` (SmoothGrid material slot 15).
pub const CRACKED_LAVA_EMISSIVE: f32 = 2.0;

/// Standard 4-byte Zstandard frame magic (`0xFD2FB528` little-endian).
pub const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Minimum byte length of an uncompressed Roblox `MaterialColors` table (23 slots * 3 RGB bytes).
const MATERIAL_COLORS_MIN_BYTES: usize = 69;

/// Safety cap for bounded zstd decompression of terrain material binary payloads.
const MAX_TERRAIN_MATERIAL_ZSTD_BYTES: usize = 64 * 1024;

/// Safely decompresses a Zstandard frame after verifying its 4-byte magic header,
/// enforcing a strict output byte ceiling to prevent decompression bombs.
/// Returns `None` if the header does not match, decompression fails, or output
/// exceeds `max_bytes`.
pub fn decompress_zstd_bounded(data: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
    if data.len() < ZSTD_MAGIC.len() || data[..4] != ZSTD_MAGIC {
        return None;
    }
    let decoder = zstd::stream::read::Decoder::new(data).ok()?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut out = Vec::new();
    decoder.take(limit).read_to_end(&mut out).ok()?;
    if out.len() > max_bytes {
        return None;
    }
    Some(out)
}

/// Writes the emissive strength for a terrain palette entry into row `entry + 1`, `.w`.
pub fn set_emissive(params: &mut [[f32; 4]], entry: usize, material: u8) {
    if let Some(row) = entry.checked_add(1).and_then(|idx| params.get_mut(idx)) {
        row[3] = if material == 15 { CRACKED_LAVA_EMISSIVE } else { 0.0 };
    }
}

/// Texture sampling parameters for one face variant (top, side, or bottom).
#[derive(Clone, Debug, Default)]
pub struct Tex {
    pub pack: u64,
    /// Texture repeats per stud (`table_tiling / VOXEL_STUDS`).
    pub tiling: f32,
    /// Inverse detiling offset scale (`1.0 / detiling` when `detiling > 0`).
    pub detiling: f32,
    /// Random per-cell rotation scale.
    pub rotation: f32,
    /// Height-blend remap range and sharpness.
    pub blend_min: f32,
    pub blend_max: f32,
    pub blend_scale: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Material {
    #[cfg_attr(not(test), allow(dead_code))]
    pub name: String,
    /// Top, side, bottom face texture entries.
    pub faces: [Option<Tex>; 3],
    /// True for cube-mapped materials (e.g. Brick, WoodPlanks).
    pub cube: bool,
    /// Mesher surface deformation parameters.
    pub shape: crate::terrain::Shape,
    pub default_color: [u8; 3],
    pub avg_albedo: [u8; 3],
}

struct Tables {
    pre2022: Vec<Material>,
    v2022: Vec<Material>,
}

fn parse_tex(v: &Value) -> Option<Tex> {
    let pack = v
        .get("texturePackId")?
        .as_str()?
        .trim_start_matches("rbxassetid://")
        .parse::<u64>()
        .ok()?;
    let read_f32 = |key: &str, default: f64| {
        v.get(key).and_then(Value::as_f64).unwrap_or(default) as f32
    };
    let blend = v.get("blend");
    let read_blend = |key: &str, default: f64| {
        blend
            .and_then(|b| b.get(key))
            .and_then(Value::as_f64)
            .unwrap_or(default) as f32
    };
    let raw_detiling = read_f32("detiling", 0.0);
    Some(Tex {
        pack,
        tiling: read_f32("tiling", 0.5) / VOXEL_STUDS,
        detiling: if raw_detiling > 0.0 { 1.0 / raw_detiling } else { 0.0 },
        rotation: read_f32("rotation", 0.0),
        blend_min: read_blend("min", 0.0),
        blend_max: read_blend("max", 1.0),
        blend_scale: read_blend("scale", 0.1),
    })
}

fn active_deform_mode(entry: &Value) -> Option<&'static str> {
    ["shift", "cubify", "quantize"]
        .into_iter()
        .filter(|key| entry.get(*key).is_some())
        .last()
}

fn parse_rgb(v: Option<&Value>) -> [u8; 3] {
    let arr = v.and_then(Value::as_array);
    let ch = |idx: usize| {
        arr.and_then(|a| a.get(idx))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u8
    };
    [ch(0), ch(1), ch(2)]
}

fn parse_table(list: &Value, colors: &Value, base_key: &str, avg_key: &str) -> Vec<Material> {
    let Some(items) = list.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let shared = m.get("texture").and_then(parse_tex);
            let top = m.get("texture_top").and_then(parse_tex).or_else(|| shared.clone());
            let side = m.get("texture_side").and_then(parse_tex).or_else(|| shared.clone());
            let bottom = m.get("texture_bottom").and_then(parse_tex).or_else(|| top.clone());
            let mode = active_deform_mode(m);
            let kind = m.get("type").and_then(Value::as_str);
            Material {
                name: m.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
                faces: [top, side, bottom],
                cube: m.get("mapping").and_then(Value::as_str) == Some("cube"),
                shape: crate::terrain::Shape {
                    shift: if mode == Some("shift") {
                        m.get("shift").and_then(Value::as_f64).unwrap_or(0.0) as f32
                    } else {
                        0.0
                    },
                    quantize: if mode == Some("quantize") {
                        m.get("quantize").and_then(Value::as_f64).unwrap_or(0.0) as f32
                    } else {
                        0.0
                    },
                    cubify: mode == Some("cubify")
                        && m.get("cubify").and_then(Value::as_f64).unwrap_or(0.0) > 0.0,
                    faceted: matches!(kind, Some("hard" | "hardsoft")),
                    hardsoft: kind == Some("hardsoft"),
                },
                default_color: parse_rgb(colors.get(base_key).and_then(|c| c.get(i))),
                avg_albedo: parse_rgb(colors.get(avg_key).and_then(|c| c.get(i))),
            }
        })
        .collect()
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let json: Value = serde_json::from_str(include_str!("../../../assets/terrain-materials.json"))
            .unwrap_or(Value::Null);
        let colors = json.get("colors").cloned().unwrap_or(Value::Null);
        Tables {
            pre2022: parse_table(&json["pre2022"], &colors, "baseColorsPre2022", "avgAlbedoPre2022"),
            v2022: parse_table(&json["2022"], &colors, "baseColors2022", "avgAlbedo2022"),
        }
    })
}

/// Returns true if `pack` belongs to the pre-2022 YCoCg terrain texture table.
pub fn pre2022_pack(pack: u64) -> bool {
    tables()
        .pre2022
        .iter()
        .flat_map(|m| m.faces.iter().flatten())
        .any(|t| t.pack == pack)
}

/// Looks up the terrain material table entry for SmoothGrid material slot `m`.
pub fn material(m: u8, use2022: bool) -> Option<&'static Material> {
    let t = tables();
    let list = if use2022 { &t.v2022 } else { &t.pre2022 };
    list.get(m as usize)
}

pub(crate) fn default_colors_2022() -> rbx_dom_weak::types::MaterialColors {
    use rbx_dom_weak::types::{Color3uint8, MaterialColors, TerrainMaterials};
    static COLORS: OnceLock<MaterialColors> = OnceLock::new();
    COLORS
        .get_or_init(|| {
            let mut colors = MaterialColors::new();
            for mat in &tables().v2022 {
                if let Ok(slot) = mat.name.parse::<TerrainMaterials>() {
                    let [r, g, b] = mat.default_color;
                    colors.set_color(slot, Color3uint8::new(r, g, b));
                }
            }
            colors
        })
        .clone()
}

/// Computes HSV recoloring coefficients `(val_scale, cos(dH) * sat_scale * val_scale,
/// sin(dH) * sat_scale * val_scale)` mapping `default` RGB to `color` RGB.
pub fn recolor(default: [f32; 3], color: [f32; 3]) -> [f32; 3] {
    let rgb_to_hsv = |c: [f32; 3]| {
        let max = c[0].max(c[1]).max(c[2]);
        let min = c[0].min(c[1]).min(c[2]);
        let delta = max - min;
        let h = if delta <= 0.0 {
            0.0
        } else if max == c[0] {
            ((c[1] - c[2]) / delta).rem_euclid(6.0) / 6.0
        } else if max == c[1] {
            ((c[2] - c[0]) / delta + 2.0) / 6.0
        } else {
            ((c[0] - c[1]) / delta + 4.0) / 6.0
        };
        let s = if max > 0.0 { delta / max } else { 0.0 };
        (h, s, max)
    };
    let (h0, s0, v0) = rgb_to_hsv(default);
    let (h1, s1, v1) = rgb_to_hsv(color);
    let clamped_ratio = |num: f32, den: f32| {
        if den > 0.0 {
            (num / den).clamp(0.0, 2.0)
        } else if num > 0.0 {
            2.0
        } else {
            1.0
        }
    };
    let val_scale = clamped_ratio(v1, v0);
    let sat_scale = clamped_ratio(s1, s0);
    let theta = (h1 - h0) * std::f32::consts::TAU;
    [
        val_scale,
        theta.cos() * sat_scale * val_scale,
        theta.sin() * sat_scale * val_scale,
    ]
}

/// Sets the direct tint parameter row (`entry + 2`) for 2022 materials or
/// active `MaterialService` overrides.
pub fn set_override_tint(
    params: &mut [[f32; 4]],
    entry: usize,
    doc: &crate::doc::Document,
    m: u8,
    use2022: bool,
    rgb: [u8; 3],
) {
    if (use2022 && m >= 2) || terrain_override(doc, m, use2022).is_some() {
        if let Some(row) = entry.checked_add(2).and_then(|idx| params.get_mut(idx)) {
            *row = [
                rgb[0] as f32 / 255.0,
                rgb[1] as f32 / 255.0,
                rgb[2] as f32 / 255.0,
                1.0,
            ];
        }
    }
}

fn decode_material_color_slice(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() >= ZSTD_MAGIC.len() && raw[..4] == ZSTD_MAGIC {
        let decompressed = decompress_zstd_bounded(raw, MAX_TERRAIN_MATERIAL_ZSTD_BYTES)?;
        return (decompressed.len() >= MATERIAL_COLORS_MIN_BYTES).then_some(decompressed);
    }
    (raw.len() >= MATERIAL_COLORS_MIN_BYTES).then(|| raw.to_vec())
}

/// Extracts raw `MaterialColors` bytes from any Variant representation used
/// across place files, Team Create replication, or Luau writes.
pub fn material_colors_bytes(v: &rbx_dom_weak::types::Variant) -> Option<Vec<u8>> {
    use rbx_dom_weak::types::Variant;
    match v {
        Variant::MaterialColors(c) => Some(c.encode()),
        Variant::BinaryString(b) => decode_material_color_slice(b.as_ref()),
        Variant::SharedString(s) => decode_material_color_slice(s.data()),
        Variant::String(s) => decode_material_color_slice(s.as_bytes()),
        _ => None,
    }
}

/// Computes a generation hash over terrain material palette inputs so GPU
/// palette uploads invalidate immediately on color or override edits.
pub fn palette_generation(doc: &crate::doc::Document, packs: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let use2022 = crate::doc::use_2022_materials(doc);
    packs.hash(&mut hasher);
    use2022.hash(&mut hasher);
    let parent = doc.workspace().unwrap_or(doc.dom.root_ref());
    if let Some(terrain) = doc.find_child(parent, "Terrain") {
        if let Some(bytes) = doc
            .prop(terrain, "MaterialColors")
            .as_ref()
            .and_then(material_colors_bytes)
        {
            bytes.hash(&mut hasher);
        }
    }
    for m in 2..23 {
        if let Some(tex) = terrain_override(doc, m, use2022) {
            m.hash(&mut hasher);
            tex.pack.hash(&mut hasher);
            tex.tiling.to_bits().hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// Resolves a `MaterialService` terrain `MaterialVariant` override for slot `m`.
pub fn terrain_override(doc: &crate::doc::Document, m: u8, use2022: bool) -> Option<Tex> {
    use rbx_dom_weak::types::Variant;
    let base = material(m, use2022)?;
    let ms = doc.find_child(doc.dom.root_ref(), "MaterialService")?;
    let Variant::String(override_name) = doc.prop(ms, &format!("{}Name", base.name))? else {
        return None;
    };
    if override_name.is_empty() {
        return None;
    }
    let expected_enum = crate::doc::enum_item_value("Material", &base.name)?;
    let variant_ref = doc
        .dom
        .descendants_of(ms)
        .find(|inst| {
            inst.class == "MaterialVariant"
                && inst.name == override_name
                && match doc.prop(inst.referent(), "BaseMaterial") {
                    Some(Variant::Enum(e)) => e.to_u32() == expected_enum,
                    Some(Variant::Int32(n)) => n as u32 == expected_enum,
                    None => expected_enum == 256,
                    _ => false,
                }
        })?
        .referent();

    let asset_id = |key: &str| {
        let uri = crate::doc::content_string(doc.prop(variant_ref, key))
            .or_else(|| crate::doc::content_string(doc.prop(variant_ref, &format!("{key}Content"))))?;
        crate::assets::asset_ref(&uri).map(|a| a.id)
    };
    let studs_per_tile = match doc.prop(variant_ref, "StudsPerTile") {
        Some(Variant::Float32(v)) => v,
        Some(Variant::Float64(v)) => v as f32,
        _ => 10.0,
    };
    let pack = match asset_id("TexturePack") {
        Some(pack) => pack,
        None => crate::texture_pack::register_terrain_variant(crate::texture_pack::Pack {
            color: Some(asset_id("ColorMap")?),
            normal: asset_id("NormalMap"),
            roughness: asset_id("RoughnessMap"),
            metalness: asset_id("MetalnessMap"),
            tiling: 1.0,
            ..Default::default()
        }),
    };
    Some(Tex {
        pack,
        tiling: 1.0 / studs_per_tile.max(0.01),
        blend_max: 1.0,
        blend_scale: 0.1,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_material_tables_are_complete_and_faces_are_valid() {
        for modern in [false, true] {
            for slot in 2..23 {
                let m = material(slot, modern).unwrap();
                assert_eq!(m.name, crate::terrain::material_name(slot));
                for face in m.faces.iter().flatten() {
                    assert!(face.pack > 0);
                    assert!(face.tiling > 0.0);
                    assert!(face.blend_max > face.blend_min);
                }
                let coefficients = recolor(
                    m.default_color.map(|x| x as f32 / 255.0),
                    m.default_color.map(|x| x as f32 / 255.0),
                );
                assert!((coefficients[0] - 1.0).abs() < 1e-5);
                assert!((coefficients[1] - 1.0).abs() < 1e-5);
                assert!(coefficients[2].abs() < 1e-5);
            }
        }
    }

    #[test]
    fn table_tiling_is_per_voxel_and_detiling_inverted() {
        let b = material(5, false).unwrap().faces[0].clone().unwrap();
        assert!((b.tiling - 0.2).abs() < 1e-6);
        assert!((b.detiling - 0.2).abs() < 1e-6);
        let leafy = material(19, false).unwrap();
        assert_eq!(leafy.faces[2].as_ref().unwrap().pack, 7546664715);
        assert_eq!(leafy.faces[1].as_ref().unwrap().pack, 7546666342);
    }

    #[test]
    fn cracked_lava_alone_glows() {
        let mut p = vec![[0.0f32; 4]; 8];
        set_emissive(&mut p, 0, 15);
        set_emissive(&mut p, 4, 2);
        assert_eq!(p[1][3], 2.0);
        assert_eq!(p[5][3], 0.0);
    }

    #[test]
    fn grass_has_three_faces_and_its_colours() {
        let g = material(2, false).expect("grass");
        assert_eq!(g.name, "Grass");
        assert!(g.faces.iter().all(|f| f.is_some()));
        assert_eq!(g.faces[0].as_ref().unwrap().pack, 7547336797);
        assert_eq!(g.default_color, [106, 127, 63]);
        assert!(material(5, false).unwrap().cube, "Brick maps as a cube");
    }

    #[test]
    fn recolor_follows_studios_hsv_ratios() {
        let u = |c: [u8; 3]| c.map(|x| x as f32 / 255.0);
        let [x, c, s] = recolor(u([127, 102, 63]), u([220, 40, 70]));
        assert!((x - 1.732).abs() < 0.01, "{x}");
        assert!((c - 1.94).abs() < 0.03 && (s + 2.04).abs() < 0.03, "{c} {s}");
        let [x, c, s] = recolor(u([127, 102, 63]), u([127, 102, 63]));
        assert!((x - 1.0).abs() < 1e-6 && (c - 1.0).abs() < 1e-6 && s.abs() < 1e-6);
        let [x, ..] = recolor(u([30, 30, 37]), u([255, 255, 255]));
        assert_eq!(x, 2.0);
    }

    #[test]
    fn zstd_bounded_decompression_checks_magic_and_limit() {
        assert_eq!(decompress_zstd_bounded(b"not-zstd", 1024), None);
        assert_eq!(decompress_zstd_bounded(&[0x28, 0xB5, 0x2F], 1024), None);

        let payload = vec![42u8; 128];
        let compressed = zstd::bulk::compress(&payload, 1).unwrap();
        assert_eq!(decompress_zstd_bounded(&compressed, 128), Some(payload));
        assert_eq!(decompress_zstd_bounded(&compressed, 64), None);
    }
}

#[cfg(test)]
mod live_palette_tests {
    use super::*;
    use rbx_dom_weak::{types::Variant, InstanceBuilder};

    #[test]
    fn absent_colors_follow_the_material_table_and_saved_colors_win() {
        let mut doc = crate::doc::Document::empty();
        let root = doc.dom.root_ref();
        let terrain = doc.dom.insert(root, InstanceBuilder::new("Terrain"));
        let colors = |doc: &crate::doc::Document| {
            material_colors_bytes(&doc.prop(terrain, "MaterialColors").unwrap()).unwrap()
        };
        assert_eq!(&colors(&doc)[48..51], &[115, 123, 107]);
        doc.dom.insert(
            root,
            InstanceBuilder::new("MaterialService").with_property("Use2022MaterialsXml", true),
        );
        assert_eq!(&colors(&doc)[48..51], &[80, 84, 84]);

        let mut custom = colors(&doc);
        custom[48..51].copy_from_slice(&[45, 70, 90]);
        doc.set_prop_live(
            terrain,
            rbx_dom_weak::ustr("MaterialColors"),
            Variant::BinaryString(custom.into()),
        );
        assert_eq!(&colors(&doc)[48..51], &[45, 70, 90]);
    }

    #[test]
    fn live_color_invalidates_without_mesh_change() {
        let mut doc = crate::doc::Document::empty();
        let terrain = doc.dom.insert(
            doc.dom.root_ref(),
            InstanceBuilder::new("Terrain")
                .with_property("MaterialColors", Variant::BinaryString(vec![0; 69].into())),
        );
        let initial = palette_generation(&doc, 5);
        assert_eq!(initial, palette_generation(&doc, 5));
        let mut colors = vec![0; 69];
        colors[12..15].copy_from_slice(&[220, 40, 70]);
        doc.set_prop_live(
            terrain,
            rbx_dom_weak::ustr("MaterialColors"),
            Variant::BinaryString(colors.into()),
        );
        let binary_generation = palette_generation(&doc, 5);
        let mut typed = rbx_dom_weak::types::MaterialColors::default();
        typed.set_color(
            rbx_dom_weak::types::TerrainMaterials::Grass,
            rbx_dom_weak::types::Color3uint8::new(180, 65, 45),
        );
        doc.set_prop_live(
            terrain,
            rbx_dom_weak::ustr("MaterialColors"),
            Variant::MaterialColors(typed),
        );
        assert_ne!(binary_generation, palette_generation(&doc, 5));
        assert_ne!(initial, palette_generation(&doc, 5));
        assert_ne!(palette_generation(&doc, 5), palette_generation(&doc, 6));
    }

    #[test]
    fn material_colors_bytes_decodes_all_variants() {
        let mut raw = vec![0u8; 69];
        raw[12..15].copy_from_slice(&[104, 113, 93]);
        assert_eq!(
            material_colors_bytes(&Variant::BinaryString(raw.clone().into())),
            Some(raw.clone())
        );
        assert_eq!(
            material_colors_bytes(&Variant::SharedString(
                rbx_dom_weak::types::SharedString::new(raw.clone())
            )),
            Some(raw.clone())
        );
        let ascii = "A".repeat(69);
        assert_eq!(
            material_colors_bytes(&Variant::String(ascii.clone())),
            Some(ascii.into_bytes())
        );
        assert_eq!(
            material_colors_bytes(&Variant::BinaryString(vec![1, 2, 3].into())),
            None
        );
    }
}

#[cfg(test)]
mod override_tests {
    use super::*;
    use rbx_dom_weak::{
        types::{Enum, Variant},
        InstanceBuilder,
    };

    #[test]
    fn override_lookup_requires_name_and_base_material_and_tracks_changes() {
        let mut doc = crate::doc::Document::empty();
        let ms = doc.dom.insert(
            doc.dom.root_ref(),
            InstanceBuilder::new("MaterialService").with_property("ConcreteName", "Offline"),
        );
        let v = doc.dom.insert(
            ms,
            InstanceBuilder::new("MaterialVariant")
                .with_name("Offline")
                .with_property("BaseMaterial", Variant::Enum(Enum::from_u32(816)))
                .with_property("ColorMap", "rbxassetid://7547307376")
                .with_property("StudsPerTile", 8.0_f32),
        );
        let tex = terrain_override(&doc, 4, false).unwrap();
        assert_eq!(tex.tiling, 0.125);
        assert_eq!(tex.detiling, 0.0);
        let initial = palette_generation(&doc, 0);
        doc.set_prop_live(
            v,
            rbx_dom_weak::ustr("StudsPerTile"),
            Variant::Float32(4.0),
        );
        assert_ne!(initial, palette_generation(&doc, 0));
        assert_eq!(terrain_override(&doc, 4, false).unwrap().tiling, 0.25);
        let mut params = vec![[0.0f32; 4]; 4];
        set_override_tint(&mut params, 0, &doc, 4, false, [127, 102, 63]);
        assert_eq!(params[2], [127.0 / 255.0, 102.0 / 255.0, 63.0 / 255.0, 1.0]);
        doc.set_prop_live(
            v,
            rbx_dom_weak::ustr("BaseMaterial"),
            Variant::Enum(Enum::from_u32(800)),
        );
        assert!(terrain_override(&doc, 4, false).is_none());
        let mut params = vec![[0.0f32; 4]; 4];
        set_override_tint(&mut params, 0, &doc, 4, false, [127, 102, 63]);
        assert_eq!(params[2][3], 0.0);
    }
}
