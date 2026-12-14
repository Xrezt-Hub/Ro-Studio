//! Studio's own API dump (app/api-dump.json, written by Studio
//! 0.744.0.7441077's `-API`: 942 classes, 3796 properties, 3374 functions,
//! 849 events, 652 enums), indexed for the gap telemetry and the
//! coverage table: which members exist, where they are declared, and what a
//! game script may touch (Security None).

use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Property,
    Function,
    Event,
    Callback,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Property => "property",
            Kind::Function => "function",
            Kind::Event => "event",
            Kind::Callback => "callback",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Member {
    pub kind: Kind,
    /// Security for reading / calling ("None" = any game script).
    pub security: String,
    /// Saved in place files (Serialization.CanLoad): the value a script reads
    /// is the stored one. Not saved = the engine works it out at run time.
    pub can_load: bool,
    pub read_only: bool,
    pub deprecated: bool,
    /// The Properties panel's category ("Appearance", "Data"...).
    pub category: String,
    /// Tagged Hidden or NotBrowsable: never listed in Properties.
    pub hidden: bool,
    /// API dump ValueType category ("Primitive", "DataType", "Enum", "Class").
    pub value_type_category: String,
    /// API dump ValueType name (e.g. "Color3", "GradientType", "float").
    pub value_type_name: String,
}

#[derive(Debug, Default)]
pub struct Class {
    pub superclass: Option<String>,
    pub members: HashMap<String, Member>,
    /// Declaration order, for stable listings.
    pub order: Vec<String>,
    pub creatable: bool,
    pub service: bool,
    pub not_replicated: bool,
}

#[derive(Debug, Default)]
pub struct Api {
    pub classes: HashMap<String, Class>,
    pub class_order: Vec<String>,
    /// (enum, legacy item name) → the item's name now: the dump's
    /// LegacyNames (Enum.ContextActionPriority.Default is Medium).
    pub legacy_enum_items: HashMap<(String, String), String>,
    /// Every enum of the dump: name → (item, value). Enums Studio has that
    /// the reflection database lacks (ProjectionType, OrthographicMode…)
    /// come from here (ltypes::LEnumItem).
    pub enums: HashMap<String, Vec<(String, u32)>>,
}

fn dump_path() -> std::path::PathBuf {
    std::env::var_os("ROSTUDIO_API_DUMP")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::paths::resource("api-dump.json"))
}

static API: OnceLock<Api> = OnceLock::new();

/// True once the reflection API dump has finished parsing.
pub fn is_loaded() -> bool {
    API.get().is_some()
}

/// The dump, parsed once when available. Never permanently latches `None` if
/// called before Android finishes unpacking `assets/api-dump.json`.
pub fn get() -> Option<&'static Api> {
    static INIT_LOCK: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if let Some(api) = API.get() {
        return Some(api);
    }
    let mut last_fail = INIT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(api) = API.get() {
        return Some(api);
    }
    if last_fail.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(3)) {
        return None;
    }
    let path = dump_path();
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) => {
            log::error!("api: failed to open {}: {e}", path.display());
            *last_fail = Some(std::time::Instant::now());
            return None;
        }
    };
    let reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let Some(parsed) = parse_reader(reader) else {
        log::error!("api: failed to parse {}", path.display());
        *last_fail = Some(std::time::Instant::now());
        return None;
    };
    let _ = API.set(parsed);
    API.get()
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum DumpTag {
    Flag(String),
    Meta(serde::de::IgnoredAny),
}

#[derive(serde::Deserialize)]
struct ApiDumpJson {
    #[serde(rename = "Classes", default)]
    classes: Vec<ClassRecord>,
    #[serde(rename = "Enums", default)]
    enums: Vec<EnumRecord>,
}

#[derive(serde::Deserialize)]
struct ClassRecord {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Superclass", default)]
    superclass: Option<String>,
    #[serde(rename = "Tags", default)]
    tags: Vec<DumpTag>,
    #[serde(rename = "Members", default)]
    members: Vec<MemberRecord>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SecuritySpec {
    Uniform(String),
    Split {
        #[serde(rename = "Read", default)]
        read: Option<String>,
        #[serde(rename = "Write", default)]
        write: Option<String>,
    },
}

#[derive(serde::Deserialize, Default)]
struct SerializationSpec {
    #[serde(rename = "CanLoad", default)]
    can_load: bool,
}

#[derive(serde::Deserialize, Default)]
struct ValueTypeSpec {
    #[serde(rename = "Category", default)]
    category: Option<String>,
    #[serde(rename = "Name", default)]
    name: Option<String>,
}

#[derive(serde::Deserialize)]
struct MemberRecord {
    #[serde(rename = "Name", default)]
    name: Option<String>,
    #[serde(rename = "MemberType", default)]
    member_type: Option<String>,
    #[serde(rename = "Security", default)]
    security: Option<SecuritySpec>,
    #[serde(rename = "Tags", default)]
    tags: Vec<DumpTag>,
    #[serde(rename = "Serialization", default)]
    serialization: SerializationSpec,
    #[serde(rename = "Category", default)]
    category: Option<String>,
    #[serde(rename = "ValueType", default)]
    value_type: Option<ValueTypeSpec>,
}

#[derive(serde::Deserialize)]
struct EnumRecord {
    #[serde(rename = "Name", default)]
    name: Option<String>,
    #[serde(rename = "Items", default)]
    items: Vec<EnumItemRecord>,
}

#[derive(serde::Deserialize)]
struct EnumItemRecord {
    #[serde(rename = "Name", default)]
    name: Option<String>,
    #[serde(rename = "Value", default)]
    value: Option<u64>,
    #[serde(rename = "LegacyNames", default)]
    legacy_names: Vec<String>,
}

fn contains_flag(tags: &[DumpTag], target: &str) -> bool {
    tags.iter()
        .any(|t| matches!(t, DumpTag::Flag(s) if s == target))
}

fn is_studio_editable_override(class_name: &str, member_name: &str, kind: Kind) -> bool {
    if class_name == "MaterialService" && kind == Kind::Property && member_name.ends_with("Name") {
        return true;
    }
    matches!(
        (class_name, member_name),
        ("MeshPart", "MeshId" | "MeshContent")
            | ("HttpService", "HttpEnabled")
            | ("MaterialService", "Use2022Materials")
            | ("TextChatService", "ChatVersion")
            | ("Chat", "LoadDefaultChat")
            | ("AudioDeviceInput", "Active")
            | ("GamepadService", "GamepadCursorEnabled")
            | ("NetworkSettings", "HttpProxyEnabled" | "HttpProxyURL")
            | (
                "UserGameSettings",
                "VREnabled" | "VRRotationIntensity" | "VRSafetyBubbleMode" | "VignetteEnabled"
            )
            | ("Studio", "LocalAssetsFolder")
    )
}

fn is_unhidden_override(class_name: &str, member_name: &str) -> bool {
    (class_name == "UIGradient" && matches!(member_name, "Scale" | "TileMode" | "Type"))
        || (class_name == "MaterialVariant" && member_name == "AlphaMode")
}

fn index_dump(dump: ApiDumpJson) -> Option<Api> {
    if dump.classes.is_empty() {
        return None;
    }
    let mut api = Api::default();
    api.classes.reserve(dump.classes.len());
    api.class_order.reserve(dump.classes.len());

    for cls in dump.classes {
        let is_service = contains_flag(&cls.tags, "Service");
        let is_not_creatable = contains_flag(&cls.tags, "NotCreatable");
        let mut indexed = Class {
            superclass: cls.superclass.filter(|s| s != "<<<ROOT>>>"),
            creatable: !is_not_creatable && !is_service,
            service: is_service,
            not_replicated: contains_flag(&cls.tags, "NotReplicated"),
            ..Default::default()
        };

        for m in cls.members {
            let Some(m_name) = m.name else { continue };
            let kind = match m.member_type.as_deref() {
                Some("Property") => Kind::Property,
                Some("Function") => Kind::Function,
                Some("Event") => Kind::Event,
                Some("Callback") => Kind::Callback,
                _ => continue,
            };
            let (read_sec, write_sec) = match m.security {
                Some(SecuritySpec::Uniform(s)) => (s.clone(), s),
                Some(SecuritySpec::Split { read, write }) => (
                    read.unwrap_or_else(|| "None".to_owned()),
                    write.unwrap_or_else(|| "None".to_owned()),
                ),
                None => ("None".to_owned(), "None".to_owned()),
            };
            let write_restricted =
                kind == Kind::Property && !matches!(write_sec.as_str(), "None" | "PluginSecurity");
            let read_only = !is_studio_editable_override(&cls.name, &m_name, kind)
                && (contains_flag(&m.tags, "ReadOnly") || write_restricted);
            let deprecated = contains_flag(&m.tags, "Deprecated");
            let hidden = !is_unhidden_override(&cls.name, &m_name)
                && (contains_flag(&m.tags, "Hidden") || contains_flag(&m.tags, "NotBrowsable"));
            let (vt_cat, vt_name) = match m.value_type {
                Some(vt) => (vt.category.unwrap_or_default(), vt.name.unwrap_or_default()),
                None => (String::new(), String::new()),
            };

            indexed.order.push(m_name.clone());
            indexed.members.insert(
                m_name,
                Member {
                    kind,
                    security: read_sec,
                    can_load: m.serialization.can_load,
                    read_only,
                    deprecated,
                    category: m.category.unwrap_or_default(),
                    hidden,
                    value_type_category: vt_cat,
                    value_type_name: vt_name,
                },
            );
        }

        api.class_order.push(cls.name.clone());
        api.classes.insert(cls.name, indexed);
    }

    for en in dump.enums {
        let Some(enum_name) = en.name else { continue };
        let items = api.enums.entry(enum_name.clone()).or_default();
        for item in en.items {
            let Some(item_name) = item.name else { continue };
            if let Some(val) = item.value {
                items.push((item_name.clone(), val as u32));
            }
            for legacy in item.legacy_names {
                api.legacy_enum_items
                    .insert((enum_name.clone(), legacy), item_name.clone());
            }
        }
    }

    // Ensure camera projection enums expected by PlayerModule exist even on older dumps.
    api.enums.entry("ProjectionType".into()).or_insert_with(|| {
        vec![("Perspective".into(), 0), ("Orthographic".into(), 1)]
    });
    api.enums.entry("OrthographicMode".into()).or_insert_with(|| {
        vec![("Vertical".into(), 0), ("Horizontal".into(), 1)]
    });

    Some(api)
}

fn parse_reader<R: std::io::Read>(reader: R) -> Option<Api> {
    serde_json::from_reader::<R, ApiDumpJson>(reader)
        .ok()
        .and_then(index_dump)
}

pub fn parse(text: &str) -> Option<Api> {
    serde_json::from_str::<ApiDumpJson>(text)
        .ok()
        .and_then(index_dump)
}

impl Api {
    /// The member `name` of `class` or a superclass: (declaring class, member).
    pub fn lookup<'a>(&'a self, class: &str, name: &str) -> Option<(&'a str, &'a Member)> {
        let mut cur = Some(class);
        let mut guard = 0;
        while let Some(c) = cur {
            let (k, info) = self.classes.get_key_value(c)?;
            if let Some(m) = info.members.get(name) {
                return Some((k.as_str(), m));
            }
            cur = info.superclass.as_deref();
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        None
    }

    /// Like `lookup`, with the dump's own strings: (declaring class, member
    /// name), borrowed from the parsed dump (no allocation on hot paths).
    pub fn lookup_names<'a>(&'a self, class: &str, name: &str) -> Option<(&'a str, &'a str)> {
        let mut cur = Some(class);
        let mut guard = 0;
        while let Some(c) = cur {
            let (k, info) = self.classes.get_key_value(c)?;
            if let Some((m, _)) = info.members.get_key_value(name) {
                return Some((k.as_str(), m.as_str()));
            }
            cur = info.superclass.as_deref();
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        None
    }

    /// Whether `class` is `base` or derives from it.
    pub fn is_a(&self, class: &str, base: &str) -> bool {
        let mut cur = Some(class);
        let mut guard = 0;
        while let Some(c) = cur {
            if c == base {
                return true;
            }
            cur = self.classes.get(c).and_then(|i| i.superclass.as_deref());
            guard += 1;
            if guard > 64 {
                break;
            }
        }
        false
    }

    pub fn count(&self, kind: Kind, game_only: bool) -> usize {
        self.classes
            .values()
            .flat_map(|c| c.members.values())
            .filter(|m| m.kind == kind && (!game_only || m.security == "None"))
            .count()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dump_counts_match_studio() {
        let Some(api) = super::get() else { return };
        use super::Kind::*;
        // Studio 0.744.0.7441077's own `-API` dump.
        assert_eq!(api.classes.len(), 942);
        // (+1: DataModel.ServerRegion, from Studio's current dump.)
        assert_eq!(api.count(Property, false), 3797);
        assert_eq!(api.count(Function, false), 3374);
        assert_eq!(api.count(Event, false), 849);
        let (decl, m) = api.lookup("Part", "Anchored").unwrap();
        assert_eq!(decl, "BasePart");
        assert_eq!(m.kind, Property);
        assert!(api.lookup("Part", "Destroy").is_some());
        assert_eq!(api.enums.len(), 652);
        assert!(api.lookup("UserInputService", "IsWindowFocused").is_none());
    }

    #[test]
    fn write_security_read_only_parity() {
        let Some(api) = super::get() else { return };
        let (_, tri) = api.lookup("PartOperation", "TriangleCount").unwrap();
        assert!(tri.read_only, "PartOperation.TriangleCount should be read_only");
        let (_, mesh_id) = api.lookup("MeshPart", "MeshId").unwrap();
        assert!(!mesh_id.read_only, "MeshPart.MeshId should be Studio-editable");
        let (_, mesh_content) = api.lookup("MeshPart", "MeshContent").unwrap();
        assert!(!mesh_content.read_only, "MeshPart.MeshContent should be Studio-editable");
        let (_, http_enabled) = api.lookup("HttpService", "HttpEnabled").unwrap();
        assert!(!http_enabled.read_only, "HttpService.HttpEnabled should be Studio-editable");
        let (_, use_2022) = api.lookup("MaterialService", "Use2022Materials").unwrap();
        assert!(!use_2022.read_only, "MaterialService.Use2022Materials should be Studio-editable");
        let (_, grass_name) = api.lookup("MaterialService", "GrassName").unwrap();
        assert!(!grass_name.read_only, "MaterialService.GrassName should be Studio-editable");
        let (_, plastic_name) = api.lookup("MaterialService", "PlasticName").unwrap();
        assert!(!plastic_name.read_only, "MaterialService.PlasticName should be Studio-editable");
    }
}
