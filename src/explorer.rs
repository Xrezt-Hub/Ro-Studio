//! Explorer: the instance tree, as Studio's (checks/ui/studio/explorer-*.png):
//! siblings in Studio's order (ReflectionMetadata ExplorerOrder, then name),
//! selection with Ctrl / Shift-click and the arrow keys, rename (F2), drag
//! and drop with an above / into / below indicator (several objects at once,
//! auto-scroll at the edges, auto-expand on hover), a "+" on the hovered row
//! that opens Insert Object for that object, and Studio's context menu.

use std::collections::HashSet;
use std::time::Instant;

use egui::{Pos2, Rect, RichText, Sense, Stroke, Vec2};
use rbx_dom_weak::types::Ref;

use crate::app::Editor;
use rostudio_core::doc::{DocKind, Document};
use crate::icons;

const ROW_H: f32 = 20.0;
const INDENT: f32 = 14.0;
/// Hovering a collapsed row this long while dragging expands it.
const AUTO_EXPAND_S: f32 = 0.6;
/// Dragging within this many points of the list's top or bottom scrolls it.
const AUTO_SCROLL_EDGE: f32 = 24.0;
/// Holding a pointer steady on a movable Explorer row this long enters drag-reparent mode.
const LONG_PRESS_DRAG_S: f32 = 0.36;
/// Maximum pointer drift (points) allowed during a long-press hold before cancelling it.
const LONG_PRESS_MOVE_TOLERANCE: f32 = 10.0;
/// Maximum number of recent Explorer search queries retained in history.
const MAX_SEARCH_HISTORY: usize = 8;

#[derive(Default)]
pub struct ExplorerState {
    pub expanded: HashSet<Ref>,
    pub renaming: Option<(Ref, String)>,
    pub filter: String,
    pub scroll_to: Option<Ref>,
    anchor: Option<Ref>,
    /// Scroll offset and visible height from the last frame.
    offset: f32,
    view_h: f32,
    /// Rows fully inside the visible area last frame (the self-test reads it).
    pub visible: Vec<Ref>,
    /// Row rects on screen last frame and their "+" buttons (the self-test).
    pub row_rects: Vec<(Ref, Rect)>,
    pub plus_rect: Option<(Ref, Rect)>,
    /// The Explorer has the keyboard (last click was in it): arrows move the selection.
    pub focused: bool,
    /// Drag hover: the row and when the pointer arrived (auto-expand).
    drag_hover: Option<(Ref, Instant)>,
    /// Cached flattened rows paired with the invalidation key they were built from.
    rows_cache: Option<(RowsCacheKey, std::rc::Rc<Vec<(Ref, usize)>>)>,
    /// While searching: ancestors of a match, drawn open (caret down).
    forced_open: HashSet<Ref>,
    /// The search text last frame (clearing it reveals the selection).
    last_filter: String,
    /// Touch-friendly multi-select mode (normal tap toggles selection like Ctrl+Click).
    pub multi_select: bool,
    /// Ordered direct search matches (tree display order, excluding non-matching ancestors).
    search_matches: Vec<Ref>,
    /// Fast membership check for direct search matches while painting rows.
    search_match_set: HashSet<Ref>,
    /// Current stepped match index within `search_matches`.
    search_match_idx: usize,
    /// Recent non-empty search queries (most recent first, capped at `MAX_SEARCH_HISTORY`).
    pub search_history: Vec<String>,
    /// Pending Godot-style long-press drag candidate: `(row_ref, start_pos, started_at)`.
    long_press: Option<(Ref, Pos2, Instant)>,
    /// Suppresses stray row click on pointer release immediately after a drag-reparent.
    drag_suppress_click: bool,
    /// Hovered target parent while dragging: `(target_ref, can_reparent)`.
    drag_target_info: Option<(Ref, bool)>,
}

/// Invalidation key capturing every input that affects the flattened Explorer tree.
#[derive(Clone, PartialEq, Eq)]
struct RowsCacheKey {
    doc_id: u64,
    tree_rev: u64,
    expanded_hash: u64,
    visibility_mask: u8,
    query: String,
}

/// Bitmask of current service-visibility preferences and reflection-metadata readiness.
fn service_visibility_mask() -> u8 {
    let prefs = crate::service_visibility::Prefs::current();
    let mut mask = 0u8;
    if !crate::studio_panels::class_meta().is_empty() {
        mask |= 1 << 0;
    }
    if prefs.show_hidden {
        mask |= 1 << 1;
    }
    if prefs.show_core_gui {
        mask |= 1 << 2;
    }
    if prefs.show_plugin_gui {
        mask |= 1 << 3;
    }
    mask
}

/// Returns whether the hover `+` quick-insert button is enabled in Studio settings.
fn quick_insert_button_enabled() -> bool {
    crate::studio_settings::flag("Studio", "Show plus button on hover in Explorer", true)
}

/// Order-independent fingerprint of the expanded set.
pub(crate) fn expanded_key(st: &ExplorerState) -> u64 {
    use std::hash::{Hash, Hasher};
    st.expanded.iter().fold(st.expanded.len() as u64, |acc, r| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        r.hash(&mut h);
        acc ^ h.finish()
    })
}

/// Drag payload: the instances being dragged.
#[derive(Clone)]
struct DragRefs(Vec<Ref>);

/// An Explorer drag of instances is under way (also on the frame it is let
/// go; egui drops the payload on Escape). Plugin widgets hear it as a
/// PluginDrag* drag (plugin_host/widgets_ui.rs `explorer_drag_widget`).
pub fn explorer_drag_active(ctx: &egui::Context) -> bool {
    egui::DragAndDrop::has_payload_of_type::<DragRefs>(ctx)
}

/// Returns true iff at least one instance in `refs` can legally be reparented
/// into `new_parent` (rejecting services, Terrain, DataModel root, self-drops,
/// ancestor-into-descendant cycles, and no-op same-parent drops).
pub(crate) fn can_reparent_any(doc: &Document, refs: &[Ref], new_parent: Ref) -> bool {
    if !doc.exists(new_parent) {
        return false;
    }
    doc.top_level(refs).into_iter().any(|r| {
        r != new_parent
            && !doc.is_ancestor(r, new_parent)
            && doc.can_edit_structure(r)
            && doc.dom.get_by_ref(r).is_some_and(|i| i.parent() != new_parent)
    })
}

/// Where a drop lands relative to the row under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drop {
    Above,
    Into,
    Below,
}

impl ExplorerState {
    /// Studio opens a place with every service collapsed (Workspace too);
    /// a model file shows its contents.
    pub fn expand_defaults(&mut self, doc: &Document) {
        if doc.kind == DocKind::Model {
            self.expanded.insert(doc.dom.root_ref());
        }
    }

    /// Expands every collapsed ancestor of `r`.
    pub fn expand_ancestors(&mut self, doc: &Document, r: Ref) {
        let mut cur = doc.dom.get_by_ref(r).map(|i| i.parent());
        while let Some(p) = cur {
            if p.is_none() {
                break;
            }
            self.expanded.insert(p);
            cur = doc.dom.get_by_ref(p).map(|i| i.parent());
        }
    }

    /// Records a non-empty search query into recent history (deduplicated, newest first, capped at 8).
    pub fn record_search_history(&mut self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            return;
        }
        self.search_history.retain(|existing| existing != q);
        self.search_history.insert(0, q.to_string());
        self.search_history.truncate(MAX_SEARCH_HISTORY);
    }

    /// Expands or collapses `root` and every descendant beneath it.
    pub(crate) fn set_subtree_expanded(&mut self, doc: &Document, root: Ref, expand: bool) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let Some(inst) = doc.dom.get_by_ref(node) else {
                continue;
            };
            let kids = inst.children();
            if expand {
                if !kids.is_empty() {
                    self.expanded.insert(node);
                    stack.extend_from_slice(kids);
                }
            } else {
                self.expanded.remove(&node);
                stack.extend_from_slice(kids);
            }
        }
    }
}

/// ScrollArea scroll source for Explorer: on touch / mobile mode we explicitly enable
/// `ScrollSource::ALL` (`DragScroll::Always` + wheel + scroll bar) so vertical/horizontal
/// touch swipes always scroll even when `Touch::filter` intercepts raw `Event::Touch`.
pub(crate) fn explorer_scroll_source(touch_scroll_mode: bool) -> egui::scroll_area::ScrollSource {
    if touch_scroll_mode {
        egui::scroll_area::ScrollSource::ALL
    } else {
        egui::scroll_area::ScrollSource::default()
    }
}

/// Row interaction sense for Explorer: on touch, full rows MUST use `Sense::click()` only
/// (never `Sense::click_and_drag()`), so vertical touch swipes over selected or unselected rows
/// are never hijacked as drag-and-drop ghosts instead of scrolling the `ScrollArea`.
/// Desktop keeps full-row `Sense::click_and_drag()` for standard mouse DnD reparenting.
pub(crate) fn explorer_row_sense(touch_scroll_mode: bool) -> Sense {
    if touch_scroll_mode {
        Sense::click()
    } else {
        Sense::click_and_drag()
    }
}

/// Studio's sibling order: ReflectionMetadata ExplorerOrder (an int on
/// ReflectionMetadataClass, category "Reflection", registered by
///), then the name A–Z (measured in an offline Studio).
fn sorted_children(doc: &Document, r: Ref) -> Vec<Ref> {
    let Some(inst) = doc.dom.get_by_ref(r) else {
        return Vec::new();
    };
    // DataModel children: only the services Studio's Explorer lists
    // (crate::service_visibility); the rest stay in the DataModel.
    let listed: Option<HashSet<Ref>> = (r == doc.dom.root_ref()).then(|| {
        crate::service_visibility::listed_root_children(doc, crate::service_visibility::Prefs::current())
            .into_iter()
            .collect()
    });
    let mut kids: Vec<(i32, String, Ref)> = inst
        .children()
        .iter()
        .filter(|c| listed.as_ref().is_none_or(|l| l.contains(c)))
        .filter_map(|c| doc.dom.get_by_ref(*c))
        .map(|i| (crate::studio_panels::explorer_order(i.class.as_str()), i.name.to_lowercase(), i.referent()))
        .collect();
    kids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    kids.into_iter().map(|(_, _, r)| r).collect()
}

/// Rows under `r` as the user expanded them.
fn flatten_open(doc: &Document, st: &ExplorerState, r: Ref, depth: usize, rows: &mut Vec<(Ref, usize)>) {
    let mut stack: Vec<(Ref, usize)> = sorted_children(doc, r).into_iter().rev().map(|r| (r, depth)).collect();
    while let Some((r, depth)) = stack.pop() {
        rows.push((r, depth));
        if st.expanded.contains(&r) {
            for c in sorted_children(doc, r).into_iter().rev() {
                stack.push((c, depth + 1));
            }
        }
    }
}

/// Relational operator used by `<Property><Op><Value>` search predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Comparison {
    fn eval_num(self, lhs: f64, rhs: f64) -> bool {
        const EPSILON: f64 = 1e-5;
        match self {
            Self::Equal => (lhs - rhs).abs() <= EPSILON,
            Self::NotEqual => (lhs - rhs).abs() > EPSILON,
            Self::Greater => lhs > rhs + EPSILON,
            Self::GreaterOrEqual => lhs >= rhs - EPSILON,
            Self::Less => lhs < rhs - EPSILON,
            Self::LessOrEqual => lhs <= rhs + EPSILON,
        }
    }

    fn eval_text(self, lhs: &str, rhs: &str) -> bool {
        let a = lhs.to_lowercase();
        let b = rhs.to_lowercase();
        match self {
            Self::Equal => a == b,
            Self::NotEqual => a != b,
            Self::Greater => a > b,
            Self::GreaterOrEqual => a >= b,
            Self::Less => a < b,
            Self::LessOrEqual => a <= b,
        }
    }

    fn eval_bool(self, lhs: bool, rhs: bool) -> bool {
        match self {
            Self::Equal => lhs == rhs,
            Self::NotEqual => lhs != rhs,
            _ => false,
        }
    }
}

/// Segment of a dot-separated hierarchy glob (e.g. `Workspace.**`, `Workspace.*`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum PathSegment {
    Exact(String),
    AnyOne,
    AnyDeep,
}

/// Single parsed predicate in an Explorer structured search query.
#[derive(Debug, Clone, PartialEq, Eq)]
enum QueryPredicate {
    /// `classname:<text>`, `class:<text>`, or `c:<text>` (substring on class name).
    ClassSubstring(String),
    /// `is:<class>` (Roblox `IsA` inheritance check using canonical class name).
    InheritsFrom(String),
    /// `tag:<text>` or `tag:"<text>"` (CollectionService tag match).
    HasTag(String),
    /// `attribute:<name>` or `attr:<name>` (instance attribute name match).
    HasAttribute(String),
    /// `<Property><Op><Value>` comparison predicate.
    PropCompare {
        key: String,
        cmp: Comparison,
        expected: String,
    },
    /// Dot-separated hierarchy glob such as `Workspace.**` or `game.Workspace.Map.*`.
    PathGlob(Vec<PathSegment>),
    /// Unprefixed token matching either instance name or class name.
    FreeText(String),
}

/// Parsed Explorer search query composed of AND-ed predicates.
struct SearchQuery {
    predicates: Vec<QueryPredicate>,
}

impl SearchQuery {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self { predicates: Vec::new() };
        }
        // Single-clause `classname:` / `class:` / `c:` allows spaces inside the class pattern.
        if let Some((head, tail)) = trimmed.split_once(':') {
            let prefix = head.trim().to_ascii_lowercase();
            let simple_class_clause = matches!(prefix.as_str(), "classname" | "class" | "c")
                && !tail.contains([':', '=', '>', '<', '*']);
            if simple_class_clause {
                let normalized: String = tail
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '"')
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                return Self {
                    predicates: vec![QueryPredicate::ClassSubstring(normalized)],
                };
            }
        }

        let predicates = tokenize_query(trimmed)
            .into_iter()
            .map(parse_single_token)
            .collect();
        Self { predicates }
    }

    fn is_empty(&self) -> bool {
        self.predicates.is_empty()
    }

    fn matches(&self, doc: &Document, inst: &rbx_dom_weak::Instance) -> bool {
        self.predicates.iter().all(|pred| eval_predicate(doc, inst, pred))
    }
}

/// Splits a query string on whitespace while preserving double-quoted spans.
fn tokenize_query(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut quoted = false;
    for ch in input.chars() {
        if ch == '"' {
            quoted = !quoted;
        } else if ch.is_whitespace() && !quoted {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

/// Resolves a class name case-insensitively against reflection metadata and API dump.
fn canonicalize_class_name(query: &str) -> String {
    let db = rostudio_core::doc::db();
    if db.classes.contains_key(query) {
        return query.to_string();
    }
    if let Some(found) = db.classes.keys().find(|k| k.eq_ignore_ascii_case(query)) {
        return found.to_string();
    }
    if let Some(api) = rostudio_core::api::get() {
        if let Some(found) = api.classes.keys().find(|k| k.eq_ignore_ascii_case(query)) {
            return found.clone();
        }
    }
    query.to_string()
}

fn parse_single_token(token: String) -> QueryPredicate {
    if let Some((raw_prefix, value)) = token.split_once(':') {
        match raw_prefix.to_ascii_lowercase().as_str() {
            "classname" | "class" | "c" => {
                let compact: String = value
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                return QueryPredicate::ClassSubstring(compact);
            }
            "is" => {
                let resolved = if value.is_empty() {
                    String::new()
                } else {
                    canonicalize_class_name(value)
                };
                return QueryPredicate::InheritsFrom(resolved);
            }
            "tag" => return QueryPredicate::HasTag(value.to_lowercase()),
            "attribute" | "attr" => return QueryPredicate::HasAttribute(value.to_lowercase()),
            _ => {}
        }
    }
    if let Some(prop) = try_parse_prop_predicate(&token) {
        return prop;
    }
    if let Some(glob) = try_parse_path_glob(&token) {
        return glob;
    }
    QueryPredicate::FreeText(token.to_lowercase())
}

fn try_parse_prop_predicate(token: &str) -> Option<QueryPredicate> {
    let bytes = token.as_bytes();
    let mut match_op: Option<(usize, usize, Comparison)> = None;
    for idx in 0..bytes.len() {
        let candidate = if idx + 1 < bytes.len() {
            match &bytes[idx..idx + 2] {
                b">=" => Some((idx, 2, Comparison::GreaterOrEqual)),
                b"<=" => Some((idx, 2, Comparison::LessOrEqual)),
                b"!=" => Some((idx, 2, Comparison::NotEqual)),
                _ => None,
            }
        } else {
            None
        }
        .or_else(|| match bytes[idx] {
            b'=' => Some((idx, 1, Comparison::Equal)),
            b'>' => Some((idx, 1, Comparison::Greater)),
            b'<' => Some((idx, 1, Comparison::Less)),
            _ => None,
        });
        if candidate.is_some() {
            match_op = candidate;
            break;
        }
    }
    let (pos, len, cmp) = match_op?;
    let key = token[..pos].trim();
    let expected = token[pos + len..].trim();
    if key.is_empty()
        || expected.is_empty()
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    Some(QueryPredicate::PropCompare {
        key: key.to_string(),
        cmp,
        expected: expected.to_string(),
    })
}

fn try_parse_path_glob(token: &str) -> Option<QueryPredicate> {
    if !token.contains('.') || !token.contains('*') {
        return None;
    }
    let mut parts: Vec<String> = token
        .split('.')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() > 1 && parts[0] == "game" {
        parts.remove(0);
    }
    if parts.is_empty() {
        return None;
    }
    let segments = parts
        .into_iter()
        .map(|seg| match seg.as_str() {
            "**" => PathSegment::AnyDeep,
            "*" => PathSegment::AnyOne,
            _ => PathSegment::Exact(seg),
        })
        .collect();
    Some(QueryPredicate::PathGlob(segments))
}

fn parse_bool_literal(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Resolves a property name case-insensitively on `inst`, falling back to reflection defaults.
fn lookup_instance_property(
    doc: &Document,
    inst: &rbx_dom_weak::Instance,
    key: &str,
) -> Option<(String, rbx_types::Variant)> {
    if let Some(val) = inst.properties.get(&rbx_dom_weak::ustr(key)) {
        return Some((key.to_string(), val.clone()));
    }
    if let Some((actual_key, val)) = inst
        .properties
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case(key))
    {
        return Some((actual_key.to_string(), val.clone()));
    }
    let db = rostudio_core::doc::db();
    if let Some(desc) = db.classes.get(inst.class.as_str()) {
        let canonical = db.superclasses_iter(desc).find_map(|cls| {
            if cls.properties.contains_key(key) {
                Some(key.to_string())
            } else {
                cls.properties
                    .keys()
                    .find(|k| k.eq_ignore_ascii_case(key))
                    .map(|k| k.to_string())
            }
        });
        if let Some(canon) = canonical {
            if let Some(val) = doc.prop(inst.referent(), &canon) {
                return Some((canon, val));
            }
        }
    }
    doc.prop(inst.referent(), key)
        .map(|val| (key.to_string(), val))
}

fn enum_item_label(class: &str, prop: &str, raw_value: u32) -> Option<String> {
    let db = rostudio_core::doc::db();
    let enum_name = db
        .classes
        .get(class)
        .and_then(|desc| {
            db.superclasses_iter(desc).find_map(|cls| match &cls.properties.get(prop)?.data_type {
                rbx_reflection::DataType::Enum(name) => Some(name.to_string()),
                _ => None,
            })
        })
        .or_else(|| {
            let api = rostudio_core::api::get()?;
            let (_, member) = api.lookup(class, prop)?;
            (member.value_type_category == "Enum" && !member.value_type_name.is_empty())
                .then(|| member.value_type_name.clone())
        })?;
    if let Some(items) = rostudio_core::api::get().and_then(|a| a.enums.get(&enum_name)) {
        if let Some((label, _)) = items.iter().find(|(_, v)| *v == raw_value) {
            return Some(label.clone());
        }
    }
    db.enums.get(enum_name.as_str()).and_then(|en| {
        en.items
            .iter()
            .find(|(_, v)| **v == raw_value)
            .map(|(k, _)| k.to_string())
    })
}

fn eval_prop_predicate(
    doc: &Document,
    inst: &rbx_dom_weak::Instance,
    key: &str,
    cmp: Comparison,
    expected: &str,
) -> bool {
    match key.to_ascii_lowercase().as_str() {
        "name" => return cmp.eval_text(&inst.name, expected),
        "classname" => return cmp.eval_text(inst.class.as_str(), expected),
        "parent" => {
            let parent_name = doc
                .dom
                .get_by_ref(inst.parent())
                .map(|p| p.name.as_str())
                .unwrap_or("");
            return cmp.eval_text(parent_name, expected);
        }
        _ => {}
    }
    let Some((canon_key, val)) = lookup_instance_property(doc, inst, key) else {
        return false;
    };
    match val {
        rbx_types::Variant::Bool(b) => parse_bool_literal(expected).is_some_and(|rhs| cmp.eval_bool(b, rhs)),
        rbx_types::Variant::Float32(v) => expected.parse::<f64>().is_ok_and(|rhs| cmp.eval_num(v as f64, rhs)),
        rbx_types::Variant::Float64(v) => expected.parse::<f64>().is_ok_and(|rhs| cmp.eval_num(v, rhs)),
        rbx_types::Variant::Int32(v) => expected.parse::<f64>().is_ok_and(|rhs| cmp.eval_num(v as f64, rhs)),
        rbx_types::Variant::Int64(v) => expected.parse::<f64>().is_ok_and(|rhs| cmp.eval_num(v as f64, rhs)),
        rbx_types::Variant::String(s) => cmp.eval_text(&s, expected),
        rbx_types::Variant::ContentId(c) => cmp.eval_text(c.as_str(), expected),
        rbx_types::Variant::Content(c) => cmp.eval_text(c.as_uri().unwrap_or(""), expected),
        rbx_types::Variant::Enum(e) => {
            let num = e.to_u32();
            if let Ok(rhs) = expected.parse::<f64>() {
                cmp.eval_num(num as f64, rhs)
            } else {
                enum_item_label(inst.class.as_str(), &canon_key, num)
                    .is_some_and(|label| cmp.eval_text(&label, expected))
            }
        }
        rbx_types::Variant::EnumItem(e) => {
            if let Ok(rhs) = expected.parse::<f64>() {
                cmp.eval_num(e.value as f64, rhs)
            } else {
                enum_item_label(inst.class.as_str(), &canon_key, e.value)
                    .is_some_and(|label| cmp.eval_text(&label, expected))
            }
        }
        rbx_types::Variant::BrickColor(bc) => cmp.eval_text(&bc.to_string(), expected),
        _ => false,
    }
}

/// Matches a lowercase instance path against parsed `PathSegment`s.
/// A trailing `AnyDeep` (`**`) requires at least one descendant segment.
fn path_glob_matches(segments: &[PathSegment], path: &[String]) -> bool {
    match segments.split_first() {
        None => path.is_empty(),
        Some((PathSegment::AnyDeep, rest)) => {
            if rest.is_empty() {
                !path.is_empty()
            } else {
                path_glob_matches(rest, path)
                    || (!path.is_empty() && path_glob_matches(segments, &path[1..]))
            }
        }
        Some((PathSegment::AnyOne, rest)) => {
            !path.is_empty() && path_glob_matches(rest, &path[1..])
        }
        Some((PathSegment::Exact(expected), rest)) => {
            path.first().is_some_and(|seg| seg == expected) && path_glob_matches(rest, &path[1..])
        }
    }
}

fn lowercase_ancestry(doc: &Document, inst: &rbx_dom_weak::Instance) -> Vec<String> {
    ancestor_chain(doc, inst.referent())
        .into_iter()
        .map(|node| node.name.to_lowercase())
        .collect()
}

fn eval_predicate(doc: &Document, inst: &rbx_dom_weak::Instance, pred: &QueryPredicate) -> bool {
    match pred {
        QueryPredicate::ClassSubstring(q) => {
            q.is_empty() || inst.class.to_lowercase().contains(q.as_str())
        }
        QueryPredicate::InheritsFrom(base) => {
            base.is_empty() || rostudio_core::doc::is_a(inst.class.as_str(), base.as_str())
        }
        QueryPredicate::HasTag(q) => match inst.properties.get(&rbx_dom_weak::ustr("Tags")) {
            Some(rbx_types::Variant::Tags(tags)) => {
                if q.is_empty() {
                    tags.iter().next().is_some()
                } else {
                    tags.iter().any(|t| t.to_lowercase().contains(q.as_str()))
                }
            }
            _ => false,
        },
        QueryPredicate::HasAttribute(q) => {
            match inst.properties.get(&rbx_dom_weak::ustr("Attributes")) {
                Some(rbx_types::Variant::Attributes(attrs)) => {
                    let allow_internal = q.starts_with("rbx_");
                    attrs.iter().any(|(k, _)| {
                        (allow_internal || !k.starts_with("RBX_"))
                            && (q.is_empty() || k.to_lowercase().contains(q.as_str()))
                    })
                }
                _ => false,
            }
        }
        QueryPredicate::PropCompare { key, cmp, expected } => {
            eval_prop_predicate(doc, inst, key, *cmp, expected)
        }
        QueryPredicate::PathGlob(segments) => {
            let path = lowercase_ancestry(doc, inst);
            path_glob_matches(segments, &path)
        }
        QueryPredicate::FreeText(q) => {
            inst.name.to_lowercase().contains(q.as_str())
                || inst.class.to_lowercase().contains(q.as_str())
        }
    }
}

/// Output of flattening the Explorer tree for rendering and search-match stepping.
struct FlattenedTree {
    rows: Vec<(Ref, usize)>,
    forced_open: HashSet<Ref>,
    direct_matches: Vec<Ref>,
}

/// Flattens the Explorer tree, applying structured search filtering when active.
/// Keeps ancestor chains visible so matches remain grounded in their hierarchy,
/// and returns direct matches in display order.
fn build_visible_tree(doc: &Document, st: &ExplorerState) -> FlattenedTree {
    let root = doc.dom.root_ref();
    let query = SearchQuery::parse(&st.filter);
    let mut rows = Vec::new();
    if query.is_empty() {
        flatten_open(doc, st, root, 0, &mut rows);
        return FlattenedTree {
            rows,
            forced_open: HashSet::new(),
            direct_matches: Vec::new(),
        };
    }

    let mut visible_nodes = HashSet::new();
    let mut forced_open = HashSet::new();
    let mut matched_set = HashSet::new();
    for inst in doc.dom.descendants() {
        let node = inst.referent();
        if node == root || !query.matches(doc, inst) {
            continue;
        }
        matched_set.insert(node);
        visible_nodes.insert(node);
        let mut parent = inst.parent();
        while parent.is_some() && parent != root && forced_open.insert(parent) {
            visible_nodes.insert(parent);
            parent = doc
                .dom
                .get_by_ref(parent)
                .map(|i| i.parent())
                .unwrap_or_else(Ref::none);
        }
    }

    fn emit_filtered(
        doc: &Document,
        st: &ExplorerState,
        visible_nodes: &HashSet<Ref>,
        forced_open: &HashSet<Ref>,
        parent: Ref,
        depth: usize,
        out: &mut Vec<(Ref, usize)>,
    ) {
        for child in sorted_children(doc, parent) {
            if !visible_nodes.contains(&child) {
                continue;
            }
            out.push((child, depth));
            if forced_open.contains(&child) {
                emit_filtered(doc, st, visible_nodes, forced_open, child, depth + 1, out);
            } else if st.expanded.contains(&child) {
                flatten_open(doc, st, child, depth + 1, out);
            }
        }
    }

    emit_filtered(doc, st, &visible_nodes, &forced_open, root, 0, &mut rows);
    let direct_matches = rows
        .iter()
        .map(|&(r, _)| r)
        .filter(|r| matched_set.contains(r))
        .collect();
    FlattenedTree {
        rows,
        forced_open,
        direct_matches,
    }
}

/// Convenience wrapper returning only display rows and forced-open ancestors.
#[cfg(test)]
fn flatten(doc: &Document, st: &ExplorerState) -> (Vec<(Ref, usize)>, HashSet<Ref>) {
    let built = build_visible_tree(doc, st);
    (built.rows, built.forced_open)
}

/// Draws a compact rounded checkbox (filled with checkmark when checked, hollow when unchecked).
fn paint_checkbox(painter: &egui::Painter, rect: Rect, checked: bool) {
    let pal = crate::studio_ui::theme::current();
    if checked {
        painter.rect_filled(rect, 3.0, pal.accent);
        let c = rect.center();
        let w = rect.width();
        let h = rect.height();
        let p0 = Pos2::new(c.x - w * 0.28, c.y + h * 0.02);
        let p1 = Pos2::new(c.x - w * 0.06, c.y + h * 0.25);
        let p2 = Pos2::new(c.x + w * 0.30, c.y - h * 0.24);
        let stroke = Stroke::new(1.6, pal.text_on_accent);
        painter.line_segment([p0, p1], stroke);
        painter.line_segment([p1, p2], stroke);
    } else {
        painter.rect_filled(rect, 3.0, pal.input_bg);
        painter.rect_stroke(rect, 3.0, Stroke::new(1.2, pal.border_strong), egui::StrokeKind::Inside);
    }
}

impl Editor {
    pub fn explorer_ui(&mut self, ui: &mut egui::Ui) {
        let _p = rostudio_core::bench::scope("explorer_build");
        let pal = crate::studio_ui::theme::current();
        // The keyboard belongs to the Explorer after a click in it.
        let panel = ui.max_rect();
        if let Some(p) = ui.input(|i| if i.pointer.any_pressed() { i.pointer.press_origin() } else { None }) {
            self.explorer.focused = panel.contains(p);
        }
        self.draw_play_target_switcher(ui);
        ui.horizontal(|ui| {
            let row_avail_w = ui.available_width().max(96.0);
            let compact_hdr = row_avail_w < 220.0;
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(2.0);
                let active = self.explorer.multi_select;
                let text_col = if active { pal.text_on_accent } else { pal.text };
                let label_galley = ui.painter().layout_no_wrap(
                    "Multi".to_string(),
                    egui::FontId::proportional(if compact_hdr { 11.0 } else { 12.0 }),
                    text_col,
                );
                let box_sz = if compact_hdr { 10.0 } else { 11.0 };
                let pad_x = if compact_hdr { 4.0 } else { 6.0 };
                let gap = if compact_hdr { 3.0 } else { 4.0 };
                let btn_w = pad_x + box_sz + gap + label_galley.size().x + pad_x;
                let btn_h = 26.0;
                let (btn_rect, btn_resp) = ui.allocate_exact_size(Vec2::new(btn_w, btn_h), Sense::click());
                let btn_resp = btn_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Toggle multi-select mode (tap rows to add/remove from selection)");
                let btn_fill = if active {
                    pal.accent
                } else if btn_resp.hovered() {
                    pal.pill_hover
                } else {
                    pal.pill_bg
                };
                let btn_stroke = if active {
                    Stroke::new(1.0, pal.accent)
                } else {
                    Stroke::new(1.0, pal.border)
                };
                ui.painter().rect_filled(btn_rect, 6.0, btn_fill);
                ui.painter().rect_stroke(btn_rect, 6.0, btn_stroke, egui::StrokeKind::Inside);
                let cb_rect = Rect::from_center_size(
                    Pos2::new(btn_rect.min.x + pad_x + box_sz * 0.5, btn_rect.center().y),
                    Vec2::splat(box_sz),
                );
                paint_checkbox(ui.painter(), cb_rect, active);
                ui.painter().galley(
                    Pos2::new(cb_rect.max.x + gap, btn_rect.center().y - label_galley.size().y * 0.5),
                    label_galley,
                    text_col,
                );
                self.ui_rects.insert("explorer.multi_select", btn_rect);
                if btn_resp.clicked() {
                    self.explorer.multi_select = !self.explorer.multi_select;
                }

                // Recent searches history popover button (compact icon button right beside search box).
                let hist_h = 26.0;
                let (hist_rect, hist_resp) = ui.allocate_exact_size(Vec2::new(22.0, hist_h), Sense::click());
                let hist_resp = hist_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Recent searches & filter syntax");
                let hist_fill = if hist_resp.hovered() { pal.pill_hover } else { pal.pill_bg };
                ui.painter().rect_filled(hist_rect, 6.0, hist_fill);
                ui.painter().rect_stroke(hist_rect, 6.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
                let hist_icon = Rect::from_center_size(hist_rect.center(), Vec2::splat(12.0));
                rostudio_engine::ti::paint(
                    ui.painter(),
                    hist_icon,
                    "chevron-down",
                    if hist_resp.hovered() { pal.text } else { pal.text_muted },
                );
                self.ui_rects.insert("explorer.search_history", hist_rect);
                egui::Popup::menu(&hist_resp).show(|ui| {
                    ui.set_min_width(210.0);
                    if self.explorer.search_history.is_empty() {
                        ui.label(RichText::new("No recent searches").small().color(pal.text_dim));
                    } else {
                        ui.label(RichText::new("Recent Searches").small().strong().color(pal.text_muted));
                        let mut picked: Option<String> = None;
                        for entry in &self.explorer.search_history {
                            if ui
                                .add(egui::Button::new(RichText::new(entry).small()).frame(false))
                                .clicked()
                            {
                                picked = Some(entry.clone());
                                ui.close();
                            }
                        }
                        if let Some(q) = picked {
                            self.explorer.filter = q;
                            self.explorer.search_match_idx = 0;
                        }
                        ui.separator();
                        if ui
                            .add(egui::Button::new(RichText::new("Clear History").small().color(pal.text_muted)).frame(false))
                            .clicked()
                        {
                            self.explorer.search_history.clear();
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.label(RichText::new("Quick Filters").small().strong().color(pal.text_muted));
                    for sample in [
                        "is:BasePart",
                        "is:Script",
                        "Anchored=true",
                        "Transparency>0",
                        "Workspace.**",
                    ] {
                        if ui
                            .add(egui::Button::new(RichText::new(sample).small().color(pal.text_muted)).frame(false))
                            .clicked()
                        {
                            self.explorer.filter = sample.to_string();
                            self.explorer.search_match_idx = 0;
                            self.explorer.record_search_history(sample);
                            ui.close();
                        }
                    }
                });

                let search_outer_w = (ui.available_width() - 2.0).max(40.0);
                let search_inner_w = (search_outer_w - 16.0).max(24.0);
                let hint = if compact_hdr {
                    "Search..."
                } else {
                    "Search (is:, Prop=, tag:, Path.**)"
                };
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.explorer.filter)
                        .hint_text(hint)
                        .desired_width(search_inner_w)
                        .min_size(egui::vec2(search_outer_w, 26.0))
                        .margin(egui::Margin::symmetric(8, 5)),
                );
                self.ui_rects.insert("explorer.search", r.rect);
                if r.lost_focus() && !self.explorer.filter.trim().is_empty() {
                    let q = self.explorer.filter.clone();
                    self.explorer.record_search_history(&q);
                }
                // Enter / Shift+Enter in the search box steps to next / previous match.
                let search_enter = r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let search_shift = ui.input(|i| i.modifiers.shift);
                if search_enter && !self.explorer.filter.trim().is_empty() {
                    let q = self.explorer.filter.clone();
                    self.explorer.record_search_history(&q);
                    if !self.explorer.search_matches.is_empty() {
                        let len = self.explorer.search_matches.len();
                        if search_shift {
                            self.explorer.search_match_idx = (self.explorer.search_match_idx + len - 1) % len;
                        } else {
                            self.explorer.search_match_idx = (self.explorer.search_match_idx + 1) % len;
                        }
                        let target = self.explorer.search_matches[self.explorer.search_match_idx];
                        self.explorer.expand_ancestors(&self.game.doc, target);
                        self.game.doc.selection = vec![target];
                        self.explorer.anchor = Some(target);
                        self.explorer.scroll_to = Some(target);
                    }
                }
                // An "x" inside the box's right end clears the search.
                if !self.explorer.filter.is_empty() {
                    let x_rect = Rect::from_center_size(
                        Pos2::new(r.rect.max.x - 10.0, r.rect.center().y),
                        Vec2::splat(14.0),
                    );
                    let x = ui.interact(x_rect, egui::Id::new("explorer_search_clear"), Sense::click());
                    let x = x.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Clear search");
                    let col = if x.hovered() { pal.text } else { pal.text_muted };
                    rostudio_engine::ti::paint(ui.painter(), x_rect, "x", col);
                    self.ui_rects.insert("explorer.search_clear", x_rect);
                    if x.clicked() {
                        self.explorer.filter.clear();
                        self.explorer.search_match_idx = 0;
                    }
                }
            });
        });
        if self.explorer.multi_select {
            ui.add_space(2.0);
            egui::Frame::new()
                .fill(pal.panel_alt)
                .stroke(Stroke::new(1.0, pal.accent))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let count = self.game.doc.selection.len();
                        ui.label(
                            RichText::new(format!("{count} selected"))
                                .small()
                                .strong()
                                .color(pal.text),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let done = ui.add(
                                egui::Button::new(RichText::new("Done").small().strong().color(pal.text_on_accent))
                                    .fill(pal.accent)
                                    .corner_radius(4.0),
                            );
                            self.ui_rects.insert("explorer.multi_done", done.rect);
                            if done.clicked() {
                                self.explorer.multi_select = false;
                            }
                            let clear = ui.add_enabled(
                                count > 0,
                                egui::Button::new(
                                    RichText::new("Clear")
                                        .small()
                                        .color(if count > 0 { pal.text } else { pal.text_dim }),
                                )
                                .fill(pal.pill_bg)
                                .corner_radius(4.0),
                            );
                            self.ui_rects.insert("explorer.multi_clear", clear.rect);
                            if clear.clicked() {
                                self.game.doc.selection.clear();
                            }
                        });
                    });
                });
        }
        // Clearing the search keeps what was picked in it in view.
        if self.explorer.filter.trim().is_empty() && !self.explorer.last_filter.trim().is_empty() {
            let sel = self.game.doc.selection.clone();
            for &s in &sel {
                self.explorer.expand_ancestors(&self.game.doc, s);
            }
            if let Some(&last) = sel.last() {
                self.explorer.scroll_to = Some(last);
            }
        }
        if self.explorer.last_filter != self.explorer.filter {
            self.explorer.last_filter = self.explorer.filter.clone();
            self.explorer.search_match_idx = 0;
        }
        let vis_mask = service_visibility_mask();
        let exp_hash = expanded_key(&self.explorer);
        let cache_hit = self.explorer.rows_cache.as_ref().is_some_and(|(k, _)| {
            k.doc_id == self.game.doc.id
                && k.tree_rev == self.game.doc.tree_revision
                && k.expanded_hash == exp_hash
                && k.visibility_mask == vis_mask
                && k.query == self.explorer.filter
        });
        let rows = if cache_hit {
            self.explorer.rows_cache.as_ref().unwrap().1.clone()
        } else {
            let _p = rostudio_core::bench::scope("explorer_rebuild");
            let built = build_visible_tree(&self.game.doc, &self.explorer);
            let rows = std::rc::Rc::new(built.rows);
            let key = RowsCacheKey {
                doc_id: self.game.doc.id,
                tree_rev: self.game.doc.tree_revision,
                expanded_hash: exp_hash,
                visibility_mask: vis_mask,
                query: self.explorer.filter.clone(),
            };
            self.explorer.forced_open = built.forced_open;
            self.explorer.search_match_set = built.direct_matches.iter().copied().collect();
            self.explorer.search_matches = built.direct_matches;
            if self.explorer.search_match_idx >= self.explorer.search_matches.len() {
                self.explorer.search_match_idx = 0;
            }
            self.explorer.rows_cache = Some((key, rows.clone()));
            rows
        };
        // Compact match navigation bar when a search query is active.
        if !self.explorer.filter.trim().is_empty() {
            ui.add_space(2.0);
            egui::Frame::new()
                .fill(pal.panel_alt)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let total = self.explorer.search_matches.len();
                        let count_text = if total == 0 {
                            "0 matches".to_string()
                        } else {
                            let cur = (self.explorer.search_match_idx % total) + 1;
                            format!("{cur} / {total}")
                        };
                        ui.label(
                            RichText::new(count_text)
                                .small()
                                .color(if total > 0 { pal.text } else { pal.text_dim }),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let sel_all = ui.add_enabled(
                                total > 0,
                                egui::Button::new(
                                    RichText::new("Select All")
                                        .small()
                                        .color(if total > 0 { pal.text } else { pal.text_dim }),
                                )
                                .fill(pal.pill_bg)
                                .corner_radius(3.0),
                            )
                            .on_hover_text("Select all matching instances");
                            self.ui_rects.insert("explorer.search_select_all", sel_all.rect);
                            if sel_all.clicked() && total > 0 {
                                let q = self.explorer.filter.clone();
                                self.explorer.record_search_history(&q);
                                self.game.doc.selection = self.explorer.search_matches.clone();
                                if let Some(&first) = self.explorer.search_matches.first() {
                                    self.explorer.anchor = Some(first);
                                    self.explorer.scroll_to = Some(first);
                                }
                            }

                            let (next_rect, next_resp) = ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::click());
                            let next_resp = next_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Next match (Enter)");
                            if total > 0 && next_resp.hovered() {
                                ui.painter().rect_filled(next_rect, 3.0, pal.pill_hover);
                            }
                            rostudio_engine::ti::paint(
                                ui.painter(),
                                Rect::from_center_size(next_rect.center(), Vec2::splat(12.0)),
                                "chevron-down",
                                if total > 0 { pal.text } else { pal.text_dim },
                            );
                            self.ui_rects.insert("explorer.search_next", next_rect);
                            if next_resp.clicked() && total > 0 {
                                let q = self.explorer.filter.clone();
                                self.explorer.record_search_history(&q);
                                self.explorer.search_match_idx = (self.explorer.search_match_idx + 1) % total;
                                let target = self.explorer.search_matches[self.explorer.search_match_idx];
                                self.explorer.expand_ancestors(&self.game.doc, target);
                                self.game.doc.selection = vec![target];
                                self.explorer.anchor = Some(target);
                                self.explorer.scroll_to = Some(target);
                            }

                            let (prev_rect, prev_resp) = ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::click());
                            let prev_resp = prev_resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Previous match (Shift+Enter)");
                            if total > 0 && prev_resp.hovered() {
                                ui.painter().rect_filled(prev_rect, 3.0, pal.pill_hover);
                            }
                            rostudio_engine::ti::paint(
                                ui.painter(),
                                Rect::from_center_size(prev_rect.center(), Vec2::splat(12.0)),
                                "chevron-up",
                                if total > 0 { pal.text } else { pal.text_dim },
                            );
                            self.ui_rects.insert("explorer.search_prev", prev_rect);
                            if prev_resp.clicked() && total > 0 {
                                let q = self.explorer.filter.clone();
                                self.explorer.record_search_history(&q);
                                self.explorer.search_match_idx = (self.explorer.search_match_idx + total - 1) % total;
                                let target = self.explorer.search_matches[self.explorer.search_match_idx];
                                self.explorer.expand_ancestors(&self.game.doc, target);
                                self.game.doc.selection = vec![target];
                                self.explorer.anchor = Some(target);
                                self.explorer.scroll_to = Some(target);
                            }
                        });
                    });
                });
        }
        ui.add_space(2.0);
        if self.explorer.focused && self.explorer.renaming.is_none() && !ui.ctx().egui_wants_keyboard_input() {
            self.explorer_keys(ui, &rows);
        }
        // show_rows spaces rows by row height + item spacing: zero the
        // spacing so row i sits exactly at i * ROW_H.
        ui.spacing_mut().item_spacing.y = 0.0;
        let dragging = egui::DragAndDrop::has_payload_of_type::<DragRefs>(ui.ctx());
        let toolbox_dragging =
            egui::DragAndDrop::has_payload_of_type::<crate::toolbox::ui::ToolboxDrag>(ui.ctx());
        self.explorer.drag_target_info = None;
        let touch_mode = cfg!(target_os = "android") || rostudio_core::rostudio_settings::mobile_floating_windows();
        let touch_scroll_mode = !rostudio_engine::touch_input::kbm_active()
            && (touch_mode || ui.ctx().input(|i| i.has_touch_screen()));
        let mut scroll_source = explorer_scroll_source(touch_scroll_mode);
        if dragging || toolbox_dragging {
            scroll_source.drag = egui::scroll_area::DragScroll::Never;
        }
        let mut scroll = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(scroll_source)
            .id_salt("explorer_scroll");
        if let Some(target) = self.explorer.scroll_to.take() {
            if let Some(idx) = rows.iter().position(|(r, _)| *r == target) {
                let view_h = if self.explorer.view_h > 0.0 { self.explorer.view_h } else { ui.available_height() };
                let cur = self.explorer.offset;
                let y = idx as f32 * ROW_H;
                if y < cur || y + ROW_H > cur + view_h {
                    scroll = scroll.vertical_scroll_offset((y - view_h * 0.4).max(0.0));
                }
            }
        }
        let mut actions: Vec<RowAction> = Vec::new();
        let mut drawn: Vec<(Ref, Rect)> = Vec::new();
        self.explorer.plus_rect = None;
        let out = scroll.show_rows(ui, ROW_H, rows.len(), |ui, range| {
            // Dragging near the top or bottom edge scrolls the list.
            if dragging {
                let clip = ui.clip_rect();
                if let Some(p) = ui.ctx().pointer_latest_pos() {
                    if clip.x_range().contains(p.x) {
                        if p.y < clip.min.y + AUTO_SCROLL_EDGE && p.y > clip.min.y - AUTO_SCROLL_EDGE {
                            ui.scroll_with_delta(Vec2::new(0.0, 6.0));
                        } else if p.y > clip.max.y - AUTO_SCROLL_EDGE && p.y < clip.max.y + AUTO_SCROLL_EDGE {
                            ui.scroll_with_delta(Vec2::new(0.0, -6.0));
                        }
                    }
                }
            }
            let avail_w = ui.available_width();
            let mut row_w = avail_w;
            for i in range.clone() {
                let (r, depth) = rows[i];
                let name_len = self.game.doc.dom.get_by_ref(r).map(|inst| inst.name.len()).unwrap_or(8);
                let needed = 16.0 + depth as f32 * INDENT + 44.0 + name_len as f32 * 7.6 + 40.0;
                if needed > row_w {
                    row_w = needed;
                }
            }
            let sel_set: Option<HashSet<Ref>> = (self.game.doc.selection.len() > 8)
                .then(|| self.game.doc.selection.iter().copied().collect());
            let show_plus = quick_insert_button_enabled();
            for i in range {
                let (r, depth) = rows[i];
                let top = ui.cursor().min.y;
                self.explorer_row(ui, r, depth, i, row_w, sel_set.as_ref(), show_plus, touch_mode, touch_scroll_mode, &mut actions);
                drawn.push((r, Rect::from_min_max(egui::pos2(ui.min_rect().min.x, top), egui::pos2(ui.max_rect().max.x, top + ROW_H))));
                self.hud.explorer_rows += 1;
            }
            // Space below the rows accepts drops onto the default parent.
            let rest = ui.available_rect_before_wrap();
            if rest.height() > 4.0 {
                let resp = ui.allocate_rect(rest, Sense::click());
                let ptr_pos = ui.ctx().pointer_hover_pos().or_else(|| ui.ctx().pointer_latest_pos());
                let released_here = resp.dnd_release_payload::<DragRefs>().or_else(|| {
                    if dragging
                        && ui.ctx().input(|i| i.pointer.any_released())
                        && ptr_pos.is_some_and(|p| rest.contains(p) && ui.clip_rect().contains(p))
                    {
                        egui::DragAndDrop::take_payload::<DragRefs>(ui.ctx())
                    } else {
                        None
                    }
                });
                if let Some(p) = released_here {
                    actions.push(RowAction::Reparent(p.0.clone(), self.game.doc.default_parent()));
                }
                if resp.clicked() && !self.explorer.multi_select && !self.explorer.drag_suppress_click {
                    actions.push(RowAction::ClearSelection);
                }
            }
        });
        if dragging {
            self.draw_explorer_drag_ghost(ui.ctx(), touch_scroll_mode);
            ui.ctx().request_repaint();
        } else {
            self.explorer.drag_hover = None;
        }
        if !ui.ctx().input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            self.explorer.long_press = None;
            self.explorer.drag_suppress_click = false;
        }
        self.explorer.offset = out.state.offset.y;
        self.explorer.view_h = out.inner_rect.height();
        let (vis_top, vis_bottom) = (out.inner_rect.min.y, out.inner_rect.max.y);
        self.explorer.visible = drawn
            .iter()
            .filter(|(_, r)| r.min.y >= vis_top - 0.5 && r.max.y <= vis_bottom + 0.5)
            .map(|(r, _)| *r)
            .collect();
        self.explorer.row_rects = drawn;
        for a in actions {
            self.apply_row_action(a, &rows);
        }
    }

    /// During an active Play session, renders a selector bar for switching
    /// Explorer between the Server DataModel and Client 1..N DataModels.
    fn draw_play_target_switcher(&mut self, ui: &mut egui::Ui) {
        let is_play = self
            .game
            .play
            .as_ref()
            .is_some_and(|p| p.mode == rostudio_engine::runtime::RunMode::Play);
        if !is_play {
            return;
        }
        use rostudio_player::PlayViewTarget;
        let pal = crate::studio_ui::theme::current();
        let current_target = self.game.play_view_target().unwrap_or(PlayViewTarget::Client(0));
        let client_count = self.game.play_client_count().max(1);
        let mut next_target = current_target;

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("View").small().color(pal.text_muted));
            let srv = ui
                .selectable_value(&mut next_target, PlayViewTarget::Server, "Server")
                .on_hover_text("Inspect the Server DataModel (Scripts, ServerStorage, simulation)");
            self.ui_rects.insert("view.server", srv.rect);

            for idx in 0..client_count {
                let target = PlayViewTarget::Client(idx);
                let (label, tip) = if client_count == 1 {
                    (
                        "Client".to_string(),
                        "Inspect the Client DataModel (replicated state and LocalScripts)".to_string(),
                    )
                } else {
                    let num = idx + 1;
                    (
                        format!("Client {num}"),
                        format!("Inspect Client {num}'s DataModel (replicated state and LocalScripts)"),
                    )
                };
                let resp = ui
                    .selectable_value(&mut next_target, target, label)
                    .on_hover_text(tip);
                if idx == 0 {
                    self.ui_rects.insert("view.client", resp.rect);
                }
            }
        });

        if next_target != current_target {
            self.show_play_target(next_target);
        }
    }

    /// Arrow keys: Up / Down move the selection (Shift extends it), Left
    /// collapses or goes to the parent, Right expands or goes to the first child.
    fn explorer_keys(&mut self, ui: &egui::Ui, rows: &[(Ref, usize)]) {
        use egui::Key;
        let (up, down, left, right, shift) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.modifiers.shift,
            )
        });
        if !(up || down || left || right) {
            return;
        }
        let cur = self.game.doc.selection.last().copied();
        let idx = cur.and_then(|c| rows.iter().position(|(r, _)| *r == c));
        if up || down {
            let next = match idx {
                Some(i) if up => i.saturating_sub(1),
                Some(i) => (i + 1).min(rows.len().saturating_sub(1)),
                None => 0,
            };
            if let Some((r, _)) = rows.get(next) {
                let r = *r;
                if shift {
                    let anchor = self.explorer.anchor.unwrap_or(r);
                    if let (Some(a), Some(b)) = (rows.iter().position(|(x, _)| *x == anchor), Some(next)) {
                        let (lo, hi) = (a.min(b), a.max(b));
                        let mut sel: Vec<Ref> = rows[lo..=hi].iter().map(|(x, _)| *x).collect();
                        // (the moving end last: it is the one the next arrow moves)
                        sel.retain(|x| *x != r);
                        sel.push(r);
                        self.game.doc.selection = sel;
                    }
                } else {
                    self.game.doc.selection = vec![r];
                    self.explorer.anchor = Some(r);
                }
                self.explorer.scroll_to = Some(r);
            }
            return;
        }
        let Some(c) = cur else {
            return;
        };
        let has_kids = self.game.doc.dom.get_by_ref(c).is_some_and(|i| !i.children().is_empty());
        if left {
            if self.explorer.expanded.contains(&c) {
                self.explorer.expanded.remove(&c);
            } else if let Some(p) = self.game.doc.dom.get_by_ref(c).map(|i| i.parent()) {
                if p != self.game.doc.dom.root_ref() && !p.is_none() {
                    self.game.doc.selection = vec![p];
                    self.explorer.anchor = Some(p);
                    self.explorer.scroll_to = Some(p);
                }
            }
        } else if right && has_kids {
            if !self.explorer.expanded.contains(&c) {
                self.explorer.expanded.insert(c);
            } else if let Some(first) = sorted_children(&self.game.doc, c).first() {
                self.game.doc.selection = vec![*first];
                self.explorer.anchor = Some(*first);
                self.explorer.scroll_to = Some(*first);
            }
        }
    }

    fn explorer_row(&mut self, ui: &mut egui::Ui, r: Ref, depth: usize, row_idx: usize, row_w: f32, sel_set: Option<&HashSet<Ref>>, show_plus: bool, touch_mode: bool, touch_scroll_mode: bool, actions: &mut Vec<RowAction>) {
        let pal = crate::studio_ui::theme::current();
        let Some(inst) = self.game.doc.dom.get_by_ref(r) else {
            return;
        };
        let name = inst.name.clone();
        let class = inst.class.to_string();
        let shape = self.game.doc.prop(r, "Shape").and_then(|v| match v {
            rbx_types::Variant::Enum(e) => Some(e.to_u32()),
            rbx_types::Variant::EnumItem(e) => Some(e.value),
            _ => None,
        });
        let parent = inst.parent();
        let has_children = !inst.children().is_empty();
        let selected = match sel_set {
            Some(set) => set.contains(&r),
            None => self.game.doc.selection.contains(&r),
        };
        let expanded = self.explorer.expanded.contains(&r) || self.explorer.forced_open.contains(&r);

        // On touch, full rows use `Sense::click()` only (never `Sense::click_and_drag()`),
        // preventing vertical touch swipes over selected or unselected rows from hijacking
        // `ScrollArea` drag-to-scroll. Touch reparenting uses the dedicated drag handle below.
        let row_sense = explorer_row_sense(touch_scroll_mode);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, ROW_H), row_sense);
        let painter = ui.painter_at(rect);
        // Drag over this row: above / into / below by the pointer's height.
        let drop_at = |y: f32| {
            let t = (y - rect.min.y) / rect.height();
            if t < 0.25 {
                Drop::Above
            } else if t > 0.75 && !expanded {
                Drop::Below
            } else {
                Drop::Into
            }
        };
        let drag_payload = egui::DragAndDrop::payload::<DragRefs>(ui.ctx());
        let ptr_pos = resp
            .interact_pointer_pos()
            .or_else(|| ui.ctx().pointer_hover_pos())
            .or_else(|| ui.ctx().pointer_latest_pos());
        let hovered_by_drag = drag_payload.is_some()
            && (resp.dnd_hover_payload::<DragRefs>().is_some()
                || ptr_pos.is_some_and(|p| rect.contains(p) && ui.clip_rect().contains(p)));
        let drop = if hovered_by_drag {
            let pos = ptr_pos.unwrap_or(rect.center());
            Some(drop_at(pos.y))
        } else {
            None
        };
        let drop_target = drop.map(|d| match d {
            Drop::Into => r,
            Drop::Above | Drop::Below => parent,
        });
        let drop_valid = match (&drag_payload, drop_target) {
            (Some(p), Some(tgt)) => can_reparent_any(&self.game.doc, &p.0, tgt),
            _ => false,
        };
        if let Some(tgt) = drop_target {
            self.explorer.drag_target_info = Some((tgt, drop_valid));
        }
        if selected {
            painter.rect_filled(rect, 3.0, pal.explorer_selected);
        } else if drop.is_some() && drop_valid {
            painter.rect_filled(rect, 3.0, pal.accent.gamma_multiply(0.22));
        } else if resp.hovered() || drop.is_some() {
            painter.rect_filled(rect, 3.0, pal.hover);
        } else if row_idx % 2 == 1 {
            painter.rect_filled(rect, 0.0, pal.explorer_row_alt);
        }
        let left_pad = if cfg!(target_os = "android") { 8.0 } else { 4.0 };
        let cb_w = if self.explorer.multi_select { 18.0 } else { 0.0 };
        if self.explorer.multi_select {
            let cb_rect = Rect::from_center_size(
                Pos2::new(rect.min.x + left_pad + 6.0, rect.center().y),
                Vec2::splat(12.0),
            );
            paint_checkbox(&painter, cb_rect, selected);
        }
        let x0 = rect.min.x + left_pad + cb_w + depth as f32 * INDENT;
        let indicator_col = if drop_valid { pal.accent } else { pal.border_strong };
        match drop {
            Some(Drop::Into) => {
                painter.rect_stroke(rect.shrink(1.0), 3.0, Stroke::new(1.5, indicator_col), egui::StrokeKind::Inside);
            }
            Some(d) => {
                let y = if d == Drop::Above { rect.min.y + 1.0 } else { rect.max.y - 1.0 };
                painter.line_segment([Pos2::new(x0, y), Pos2::new(rect.max.x - 4.0, y)], Stroke::new(2.0, indicator_col));
                painter.circle_filled(Pos2::new(x0, y), 3.0, indicator_col);
            }
            None => {}
        }
        // Auto-expand a collapsed row the drag rests on.
        if drop.is_some() && has_children && !expanded {
            match self.explorer.drag_hover {
                Some((h, since)) if h == r => {
                    if since.elapsed().as_secs_f32() > AUTO_EXPAND_S {
                        self.explorer.expanded.insert(r);
                        self.explorer.drag_hover = None;
                    }
                }
                _ => self.explorer.drag_hover = Some((r, Instant::now())),
            }
        }
        let tri_rect = Rect::from_center_size(Pos2::new(x0 + 6.0, rect.center().y), Vec2::splat(12.0));
        if has_children {
            let glyph = if expanded { "caret-down-filled" } else { "caret-right-filled" };
            rostudio_engine::ti::paint(&painter, tri_rect, glyph, pal.text_muted);
        }
        let icon_rect = Rect::from_center_size(Pos2::new(x0 + 22.0, rect.center().y), Vec2::splat(16.0));
        if !icons::paint_part_icon(&painter, icon_rect, &class, shape) {
            icons::paint_class_icon(&painter, icon_rect, &class);
        }
        let text_pos = Pos2::new(x0 + 34.0, rect.center().y);
        // The "+" just right of the name while the row is hovered (Studio's quick insert).
        // Only measure text width when the row is actually hot so we don't lay out every
        // visible row's name twice per frame.

        let renaming = self.explorer.renaming.as_ref().is_some_and(|(rr, _)| *rr == r);
        let vis_right = rect.max.x.min(ui.clip_rect().max.x);
        // On Android touch, omit the right-edge drag handle so right-thumb vertical
        // scrolling over selected Explorer rows is never hijacked by row drag-and-drop.
        let android_touch = cfg!(target_os = "android") && !rostudio_engine::touch_input::kbm_active();
        let show_touch_drag_handle = touch_scroll_mode
            && !android_touch
            && selected
            && !self.explorer.multi_select
            && !renaming
            && !egui::DragAndDrop::has_any_payload(ui.ctx());
        let drag_handle_rect = if show_touch_drag_handle {
            let hr = Rect::from_center_size(
                Pos2::new((vis_right - 10.0).max(rect.min.x + 10.0), rect.center().y),
                Vec2::new(16.0, ROW_H - 2.0),
            );
            let hresp = ui
                .interact(hr, egui::Id::new(("explorer_drag_handle", r)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text("Drag to reparent");
            if hresp.hovered() || hresp.dragged() {
                painter.rect_filled(hr, 3.0, pal.pill_hover);
            }
            let dot_col = if hresp.hovered() || hresp.dragged() {
                pal.selection_text
            } else {
                pal.text_muted
            };
            let hc = hr.center();
            for dx in [-2.2_f32, 2.2] {
                for dy in [-3.5_f32, 0.0, 3.5] {
                    painter.circle_filled(Pos2::new(hc.x + dx, hc.y + dy), 1.0, dot_col);
                }
            }
            if hresp.drag_started() {
                let refs = self.game.doc.selection.clone();
                hresp.dnd_set_drag_payload(DragRefs(refs));
            }
            Some(hr)
        } else {
            None
        };

        let row_hot = show_plus
            && (ui.rect_contains_pointer(rect) || (touch_mode && selected))
            && !egui::DragAndDrop::has_any_payload(ui.ctx());
        let (plus_rect, plus) = if row_hot {
            let label = if name.is_empty() { format!("({class})") } else { name.clone() };
            let name_w = ui.fonts_mut(|f| f.layout_no_wrap(label, egui::FontId::proportional(13.0), pal.text).size().x);
            let right_limit = if let Some(hr) = drag_handle_rect {
                hr.min.x - 10.0
            } else {
                vis_right - 10.0
            };
            let plus_x = (text_pos.x + name_w + 6.0 + 8.0)
                .min(right_limit)
                .max(rect.min.x + 10.0);
            let pr = Rect::from_center_size(Pos2::new(plus_x, rect.center().y), Vec2::splat(16.0));
            let resp = ui.interact(pr, egui::Id::new(("explorer_plus", r)), Sense::click());
            (pr, Some(resp))
        } else {
            (Rect::NOTHING, None)
        };
        if let Some(p) = &plus {
            if p.hovered() {
                painter.rect_filled(plus_rect.expand(1.0), 4.0, pal.pill_hover);
            }
            rostudio_engine::ti::paint(&painter, plus_rect, "plus", if p.hovered() { pal.text } else { pal.text_muted });
            self.explorer.plus_rect = Some((r, plus_rect));
        }

        if renaming {
            let edit_rect = Rect::from_min_max(Pos2::new(text_pos.x, rect.min.y + 1.0), Pos2::new(rect.max.x - 4.0, rect.max.y - 1.0));
            let mut text = self.explorer.renaming.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
            let edit = ui.put(edit_rect, egui::TextEdit::singleline(&mut text).margin(Vec2::new(2.0, 0.0)));
            // A press anywhere else (the 3D view included, which egui's focus
            // never sees) ends the rename and keeps the new name, as in Studio.
            let clicked_out = ui.input(|i| {
                i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !edit_rect.contains(p))
            });
            // (while lacking only, and not back from a loss, which ends the
            // rename below: a request interrupts the IME, which hides and
            // shows a soft keyboard again, and a keyboard the user hid
            // releases the focus — android/keyboard.rs)
            if !clicked_out && !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if esc {
                self.explorer.renaming = None;
            } else if enter || edit.lost_focus() || clicked_out {
                actions.push(RowAction::Rename(r, text));
            } else {
                self.explorer.renaming = Some((r, text));
            }
        } else {
            let filter_active = !self.explorer.filter.trim().is_empty();
            let is_non_match_ancestor = filter_active && !self.explorer.search_match_set.contains(&r);
            let color = if selected {
                pal.selection_text
            } else if is_non_match_ancestor {
                pal.text_muted
            } else {
                pal.text
            };
            let (label, col) = if name.is_empty() { (format!("({class})"), pal.text_dim) } else { (name.clone(), color) };
            let mut text_max_x = (rect.max.x - 4.0).max(text_pos.x);
            if let Some(hr) = drag_handle_rect {
                text_max_x = text_max_x.min((hr.min.x - 4.0).max(text_pos.x));
            }
            if plus.is_some() {
                text_max_x = text_max_x.min((plus_rect.min.x - 4.0).max(text_pos.x));
            }
            let text_clip = Rect::from_min_max(
                Pos2::new(text_pos.x, rect.min.y),
                Pos2::new(text_max_x, rect.max.y),
            );
            painter.with_clip_rect(text_clip).text(
                text_pos,
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(13.0),
                col,
            );
        }

        // Interaction.
        if let Some(p) = plus.filter(|p| p.clicked()) {
            actions.push(RowAction::InsertDialog(r, p.rect.right_bottom()));
            return;
        }
        let tri_pad = if cfg!(target_os = "android") { 6.0 } else { 3.0 };
        let on_tri = has_children && resp.interact_pointer_pos().is_some_and(|p| tri_rect.expand(tri_pad).contains(p));
        let any_dnd = egui::DragAndDrop::has_any_payload(ui.ctx());
        let can_drag_row = self.game.doc.can_edit_structure(r) && !renaming;

        // Register movable Explorer rows for touch hold-to-drag so normal swipes
        // still scroll smoothly while holding steady (~320-360ms) enters drag-reparent.
        if can_drag_row && !any_dnd && !egui::Popup::is_any_open(ui.ctx()) {
            let vis = rect.intersect(ui.clip_rect());
            if vis.is_positive() {
                rostudio_engine::touch_input::register_hold_drag_rect(ui.ctx(), vis);
            }
        }

        let mut start_drag = false;
        if can_drag_row && !any_dnd && !touch_scroll_mode && resp.drag_started() {
            start_drag = true;
        }
        if can_drag_row
            && !any_dnd
            && rostudio_engine::touch_input::take_hold_drag_triggered(ui.ctx(), |pos| rect.contains(pos)).is_some()
        {
            start_drag = true;
        }
        // Godot-style steady long-press fallback (desktop mouse hold or non-filtered touch).
        if can_drag_row && !any_dnd && !start_drag && resp.is_pointer_button_down_on() && !on_tri {
            if let Some(pos) = ptr_pos {
                match self.explorer.long_press {
                    Some((cand, start, since)) if cand == r => {
                        if (pos - start).length() > LONG_PRESS_MOVE_TOLERANCE {
                            self.explorer.long_press = None;
                        } else {
                            let elapsed = since.elapsed().as_secs_f32();
                            if elapsed >= LONG_PRESS_DRAG_S {
                                start_drag = true;
                                self.explorer.long_press = None;
                            } else {
                                if elapsed > 0.12 {
                                    let frac = ((elapsed - 0.12) / (LONG_PRESS_DRAG_S - 0.12)).clamp(0.0, 1.0);
                                    let bar = Rect::from_min_size(
                                        Pos2::new(rect.min.x, rect.max.y - 2.0),
                                        Vec2::new(rect.width() * frac, 2.0),
                                    );
                                    painter.rect_filled(bar, 1.0, pal.accent);
                                }
                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
                            }
                        }
                    }
                    _ => {
                        self.explorer.long_press = Some((r, pos, Instant::now()));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
                    }
                }
            }
        } else if self.explorer.long_press.is_some_and(|(cand, _, _)| cand == r)
            && !resp.is_pointer_button_down_on()
        {
            self.explorer.long_press = None;
        }

        if start_drag {
            // Dragging a selected row carries the full selection; dragging an unselected
            // row carries that row alone and synchronizes the active selection (unless
            // multi-select or a modifier key is active) so drop targets reading Selection
            // stay consistent.
            let payload = if selected {
                self.game.doc.selection.clone()
            } else {
                let modifier_held = ui.input(|i| i.modifiers.command || i.modifiers.shift);
                if !self.explorer.multi_select && !modifier_held {
                    actions.push(RowAction::Click(r, false, false));
                }
                vec![r]
            };
            egui::DragAndDrop::set_payload(ui.ctx(), DragRefs(payload));
            self.explorer.long_press = None;
            self.explorer.drag_suppress_click = true;
            ui.ctx().request_repaint();
        }

        if resp.clicked() && !self.explorer.drag_suppress_click && !any_dnd {
            if on_tri {
                actions.push(RowAction::Toggle(r));
            } else {
                let m = ui.input(|i| i.modifiers);
                let toggle = m.command || self.explorer.multi_select;
                actions.push(RowAction::Click(r, toggle, m.shift));
            }
        }
        if resp.double_clicked() && !on_tri && !self.explorer.multi_select && !self.explorer.drag_suppress_click {
            if matches!(class.as_str(), "Script" | "LocalScript" | "ModuleScript") {
                actions.push(RowAction::OpenScript(r));
            } else {
                actions.push(RowAction::StartRename(r));
            }
        }

        // A Toolbox card dropped on this row: inserted into it (desktop + Android touch).
        let tb_payload_active =
            egui::DragAndDrop::has_payload_of_type::<crate::toolbox::ui::ToolboxDrag>(ui.ctx());
        let tb_hovered = tb_payload_active
            && (resp.dnd_hover_payload::<crate::toolbox::ui::ToolboxDrag>().is_some()
                || ptr_pos.is_some_and(|p| rect.contains(p) && ui.clip_rect().contains(p)));
        if tb_hovered {
            painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.5, pal.accent), egui::StrokeKind::Inside);
        }
        // (egui's dnd_release_payload takes whatever payload there is, of
        // any type: ask only for the kind being carried, or an Explorer drag
        // released here would be eaten by the Toolbox's check)
        if tb_payload_active {
            let released_tb = resp
                .dnd_release_payload::<crate::toolbox::ui::ToolboxDrag>()
                .or_else(|| {
                    if tb_hovered && ui.ctx().input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<crate::toolbox::ui::ToolboxDrag>(ui.ctx())
                    } else {
                        None
                    }
                });
            if let Some(p) = released_tb {
                self.toolbox_insert(p.0, crate::toolbox::insert::Target::Parent(r));
            }
        }
        let released_refs = resp.dnd_release_payload::<DragRefs>().or_else(|| {
            if hovered_by_drag && ui.ctx().input(|i| i.pointer.any_released()) {
                egui::DragAndDrop::take_payload::<DragRefs>(ui.ctx())
            } else {
                None
            }
        });
        if let Some(p) = released_refs {
            let rel_drop = drop.unwrap_or_else(|| {
                let pos = ptr_pos.unwrap_or(rect.center());
                drop_at(pos.y)
            });
            let target = match rel_drop {
                Drop::Into => r,
                // Above / below: beside this row, in its parent (Studio then
                // orders siblings by ExplorerOrder and name).
                Drop::Above | Drop::Below => parent,
            };
            actions.push(RowAction::Reparent(p.0.clone(), target));
        }
        let script = matches!(class.as_str(), "Script" | "LocalScript" | "ModuleScript");
        let can_paste = self.clipboard.is_some();
        resp.context_menu(|ui| {
            ui.set_min_width(200.0);
            if !selected {
                actions.push(RowAction::Click(r, self.explorer.multi_select, false));
            }
            let item = |ui: &mut egui::Ui, label: &str, enabled: bool| ui.add_enabled(enabled, egui::Button::new(label).frame(false)).clicked();
            if item(ui, "Cut", true) {
                actions.push(RowAction::Action("cut"));
                ui.close();
            }
            if item(ui, "Copy", true) {
                actions.push(RowAction::Action("copy"));
                ui.close();
            }
            if can_paste && item(ui, "Paste Into", true) {
                actions.push(RowAction::Action("paste_into"));
                ui.close();
            }
            ui.menu_button("Copy As", |ui| {
                let mut copy_entry = |ui: &mut egui::Ui, label: &str, kind: &str, value: String| {
                    if item(ui, label, true) {
                        ui.ctx().copy_text(value.clone());
                        actions.push(RowAction::Notify(format!("Copied {kind}: {value}")));
                        ui.close();
                    }
                };
                copy_entry(ui, "Copy Name", "Name", name.clone());
                copy_entry(ui, "Copy Full Name", "Full Name", format_full_name(&self.game.doc, r));
                copy_entry(ui, "Copy Luau Path", "Luau Path", format_luau_path(&self.game.doc, r));
                copy_entry(ui, "Copy ClassName", "ClassName", class.clone());
            });
            ui.separator();
            if item(ui, "Duplicate", true) {
                actions.push(RowAction::Action("duplicate"));
                ui.close();
            }
            if item(ui, "Delete", true) {
                actions.push(RowAction::Action("delete"));
                ui.close();
            }
            if item(ui, "Rename", true) {
                actions.push(RowAction::StartRename(r));
                ui.close();
            }
            ui.separator();
            if item(ui, "Group as Model", true) {
                actions.push(RowAction::Action("group"));
                ui.close();
            }
            if item(ui, "Group as Folder", true) {
                actions.push(RowAction::GroupFolder);
                ui.close();
            }
            if matches!(class.as_str(), "Model" | "Folder") && item(ui, "Ungroup", true) {
                actions.push(RowAction::Action("ungroup"));
                ui.close();
            }
            let (allow_combine, allow_negate, allow_separate) = (
                self.can_csg_combine(),
                self.can_csg_negate(),
                self.can_csg_separate(),
            );
            ui.menu_button("Solid Modeling", |ui| {
                for (label, enabled, action) in [
                    ("Union", allow_combine, RowAction::CsgUnion),
                    ("Intersect", allow_combine, RowAction::CsgIntersect),
                    ("Negate", allow_negate, RowAction::CsgNegate),
                    ("Separate", allow_separate, RowAction::CsgSeparate),
                ] {
                    if item(ui, label, enabled) {
                        actions.push(action);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Insert", |ui| {
                if item(ui, "Insert Part", true) {
                    actions.push(RowAction::Insert("Part", r));
                    ui.close();
                }
                if item(ui, "Insert Object...", true) {
                    let at = resp
                        .interact_pointer_pos()
                        .or_else(|| ui.ctx().pointer_latest_pos())
                        .unwrap_or(rect.center());
                    actions.push(RowAction::InsertDialog(r, at));
                    ui.close();
                }
                if item(ui, "Import Roblox Model", true) {
                    actions.push(RowAction::ImportModel(r));
                    ui.close();
                }
            });
            ui.menu_button("Hierarchy", |ui| {
                if item(ui, "Select Children", true) {
                    actions.push(RowAction::SelectChildren(r));
                    ui.close();
                }
                if item(ui, "Expand All", has_children) {
                    actions.push(RowAction::ExpandAll(r));
                    ui.close();
                }
                if item(ui, "Collapse All", has_children) {
                    actions.push(RowAction::CollapseAll(r));
                    ui.close();
                }
            });
            ui.separator();
            if item(ui, "Zoom to", true) {
                actions.push(RowAction::Action("focus"));
                ui.close();
            }
            ui.separator();
            let exportable_3d = can_export_explorer_row(
                &self.game.doc,
                &self.game.scene,
                &self.game.doc.selection,
                r,
                selected,
                self.explorer.multi_select,
            );
            ui.menu_button("Save / Export", |ui| {
                if item(ui, "Save to Roblox...", true) {
                    actions.push(RowAction::SaveSelectionToRoblox);
                    ui.close();
                }
                if item(ui, "Save to File...", true) {
                    actions.push(RowAction::SaveSelection);
                    ui.close();
                }
                if script && item(ui, "Save Script as .luau / .lua...", true) {
                    actions.push(RowAction::SaveSelectionLua);
                    ui.close();
                }
                ui.separator();
                for (label, action) in [
                    ("Export Selection as .obj...", RowAction::ExportSelectionObj),
                    ("Export Selection as .glb...", RowAction::ExportSelectionGlb),
                ] {
                    if item(ui, label, exportable_3d) {
                        actions.push(action);
                        ui.close();
                    }
                }
            });
            if script {
                ui.separator();
                if item(ui, "Edit Source", true) {
                    actions.push(RowAction::OpenScript(r));
                    ui.close();
                }
            }
            ui.separator();
            if item(ui, "Help", true) {
                crate::browser::open_url(ui.ctx(), &format!("https://create.roblox.com/docs/reference/engine/classes/{class}"));
                ui.close();
            }
        });
        resp.on_hover_text_at_pointer(RichText::new(class).small());
    }

    /// Renders a crisp Godot-style floating ghost badge for the dragged Explorer
    /// item(s) and clears any orphaned payload released outside the Explorer tree.
    fn draw_explorer_drag_ghost(&mut self, ctx: &egui::Context, touch_scroll_mode: bool) {
        let Some(payload) = egui::DragAndDrop::payload::<DragRefs>(ctx) else {
            return;
        };
        if let Some(pos) = ctx.pointer_hover_pos().or_else(|| ctx.pointer_latest_pos()) {
            let pal = crate::studio_ui::theme::current();
            let first = payload.0.first().copied();
            let (first_name, first_class, first_shape) = first
                .and_then(|r| {
                    let inst = self.game.doc.dom.get_by_ref(r)?;
                    let shape = self.game.doc.prop(r, "Shape").and_then(|v| match v {
                        rbx_types::Variant::Enum(e) => Some(e.to_u32()),
                        rbx_types::Variant::EnumItem(e) => Some(e.value),
                        _ => None,
                    });
                    Some((inst.name.clone(), inst.class.to_string(), shape))
                })
                .unwrap_or_else(|| ("Object".to_string(), "Instance".to_string(), None));
            let count = payload.0.len();
            let mut label = if count > 1 {
                format!("{first_name} (+{})", count - 1)
            } else {
                first_name
            };
            let mut border_col = pal.accent;
            if let Some((tgt, valid)) = self.explorer.drag_target_info {
                if valid {
                    if let Some(tname) = self.game.doc.dom.get_by_ref(tgt).map(|i| i.name.as_str()) {
                        label.push_str(&format!("  → {tname}"));
                    }
                } else {
                    border_col = pal.border_strong;
                }
            }
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::new("explorer_drag_ghost"),
            ));
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(12.5), pal.text);
            let badge_w = (26.0 + galley.size().x + 10.0).min(280.0);
            let badge_h = 26.0;
            let offset = if touch_scroll_mode {
                Vec2::new(10.0, -38.0)
            } else {
                Vec2::new(14.0, 10.0)
            };
            let screen = ctx.content_rect();
            let min = Pos2::new(
                (pos.x + offset.x).clamp(screen.min.x + 4.0, (screen.max.x - badge_w - 4.0).max(screen.min.x + 4.0)),
                (pos.y + offset.y).clamp(screen.min.y + 4.0, (screen.max.y - badge_h - 4.0).max(screen.min.y + 4.0)),
            );
            let badge_rect = Rect::from_min_size(min, Vec2::new(badge_w, badge_h));
            painter.rect_filled(badge_rect, 6.0, pal.popup_bg.gamma_multiply(0.95));
            painter.rect_stroke(badge_rect, 6.0, Stroke::new(1.5, border_col), egui::StrokeKind::Inside);
            let icon_rect = Rect::from_center_size(Pos2::new(badge_rect.min.x + 14.0, badge_rect.center().y), Vec2::splat(15.0));
            if !icons::paint_part_icon(&painter, icon_rect, &first_class, first_shape) {
                icons::paint_class_icon(&painter, icon_rect, &first_class);
            }
            let text_clip = Rect::from_min_max(
                Pos2::new(badge_rect.min.x + 25.0, badge_rect.min.y),
                Pos2::new(badge_rect.max.x - 6.0, badge_rect.max.y),
            );
            painter.with_clip_rect(text_clip).galley(
                Pos2::new(badge_rect.min.x + 25.0, badge_rect.center().y - galley.size().y * 0.5),
                galley,
                pal.text,
            );
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            if ctx.input(|i| i.pointer.any_released()) {
                ctx.request_repaint();
            } else {
                egui::DragAndDrop::clear_payload(ctx);
            }
        }
    }

    fn apply_row_action(&mut self, a: RowAction, rows: &[(Ref, usize)]) {
        match a {
            RowAction::Toggle(r) => {
                if !self.explorer.expanded.remove(&r) {
                    self.explorer.expanded.insert(r);
                }
            }
            RowAction::Click(r, toggle, range) => {
                if range {
                    let anchor = self.explorer.anchor.unwrap_or(r);
                    let a = rows.iter().position(|(x, _)| *x == anchor);
                    let b = rows.iter().position(|(x, _)| *x == r);
                    if let (Some(a), Some(b)) = (a, b) {
                        let (lo, hi) = (a.min(b), a.max(b));
                        self.game.doc.selection = rows[lo..=hi].iter().map(|(x, _)| *x).collect();
                        return;
                    }
                }
                if toggle {
                    if let Some(pos) = self.game.doc.selection.iter().position(|s| *s == r) {
                        self.game.doc.selection.remove(pos);
                    } else {
                        self.game.doc.selection.push(r);
                    }
                } else {
                    self.game.doc.selection = vec![r];
                }
                self.explorer.anchor = Some(r);
            }
            RowAction::ClearSelection => self.game.doc.selection.clear(),
            RowAction::StartRename(r) => {
                let name = self.game.doc.dom.get_by_ref(r).map(|i| i.name.clone()).unwrap_or_default();
                self.explorer.renaming = Some((r, name));
            }
            RowAction::Rename(r, name) => {
                self.explorer.renaming = None;
                let name = name.trim();
                if !name.is_empty() {
                    self.game.doc.rename(r, name);
                }
            }
            RowAction::Reparent(refs, parent) => {
                if refs.iter().all(|r| *r == parent || self.game.doc.dom.get_by_ref(*r).is_some_and(|i| i.parent() == parent)) {
                    return; // dropped on itself or beside itself: nothing moves
                }
                let n = self.game.doc.reparent(&refs, parent);
                if n > 0 {
                    self.explorer.expanded.insert(parent);
                    let pname = self.game.doc.dom.get_by_ref(parent).map(|i| i.name.clone()).unwrap_or_default();
                    self.info(format!("Moved {n} object(s) into {pname}"));
                } else if !refs.contains(&parent) {
                    self.warn("Cannot move there (services, the root, or into its own descendant)");
                }
            }
            RowAction::Insert(class, parent) => {
                self.explorer.expanded.insert(parent);
                self.insert_class(class, parent);
            }
            RowAction::InsertDialog(parent, at) => {
                self.explorer.expanded.insert(parent);
                self.open_insert_popup(parent, at);
            }
            RowAction::ImportModel(parent) => {
                self.insert_from_file_into(Some(parent));
            }
            RowAction::SaveSelection => self.save_selection(),
            RowAction::SaveSelectionLua => self.save_selection_as_lua(),
            RowAction::ExportSelectionObj => self.export_selection_obj(),
            RowAction::ExportSelectionGlb => self.export_selection_glb(),
            RowAction::SaveSelectionToRoblox => self.publish_selected_to_roblox(),
            RowAction::GroupFolder => {
                let sel = self.game.doc.selection.clone();
                if let Some(f) = self.game.doc.group_as(&sel, "Folder") {
                    self.select(vec![f]);
                }
            }
            RowAction::Action(act) => self.run_action(act),
            RowAction::SelectChildren(r) => {
                let kids = sorted_children(&self.game.doc, r);
                self.explorer.expanded.insert(r);
                self.game.doc.selection = kids;
            }
            RowAction::OpenScript(r) => {
                self.open_script.push(r);
            }
            RowAction::Notify(msg) => {
                self.info(msg);
            }
            RowAction::ExpandAll(r) => self.explorer.set_subtree_expanded(&self.game.doc, r, true),
            RowAction::CollapseAll(r) => self.explorer.set_subtree_expanded(&self.game.doc, r, false),
            RowAction::CsgUnion => self.csg_combine(false),
            RowAction::CsgIntersect => self.csg_combine(true),
            RowAction::CsgNegate => self.csg_negate(),
            RowAction::CsgSeparate => self.csg_separate(),
        }
    }

    fn publish_selected_to_roblox(&mut self) {
        let selected_refs = self.game.doc.selection.clone();
        let Some(&primary) = selected_refs.first() else {
            self.warn("Select one or more objects to save to Roblox.");
            return;
        };
        let primary_inst = self.game.doc.dom.get_by_ref(primary);
        let asset_name = primary_inst
            .map(|i| i.name.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("Model")
            .to_string();
        let is_single_animation = selected_refs.len() == 1
            && primary_inst.is_some_and(|i| {
                matches!(i.class.as_str(), "KeyframeSequence" | "CurveAnimation")
            });
        let asset_kind = if is_single_animation { "Animation" } else { "Model" };
        self.open_publish_dialog(asset_kind, selected_refs, asset_name);
    }
}

/// Checks whether the effective selection for right-clicked row `r` contains at
/// least one exportable 3D part in `scene`.
fn can_export_explorer_row(
    doc: &Document,
    scene: &rostudio_render::scene::Scene,
    selection: &[Ref],
    r: Ref,
    row_selected: bool,
    multi_select: bool,
) -> bool {
    if row_selected {
        crate::export_3d::selection_has_parts(doc, scene, selection)
    } else if multi_select && !selection.is_empty() {
        let mut combined = Vec::with_capacity(selection.len() + 1);
        combined.extend_from_slice(selection);
        combined.push(r);
        crate::export_3d::selection_has_parts(doc, scene, &combined)
    } else {
        crate::export_3d::selection_has_parts(doc, scene, &[r])
    }
}

/// Collects instances from just below the DataModel root down to `r` (cycle-guarded).
fn ancestor_chain<'a>(doc: &'a Document, r: Ref) -> Vec<&'a rbx_dom_weak::Instance> {
    let root = doc.dom.root_ref();
    if r == root {
        return Vec::new();
    }
    let mut chain = Vec::new();
    let mut cursor = r;
    for _ in 0..256 {
        if cursor.is_none() || cursor == root {
            break;
        }
        let Some(inst) = doc.dom.get_by_ref(cursor) else {
            break;
        };
        chain.push(inst);
        cursor = inst.parent();
    }
    chain.reverse();
    chain
}

/// Formats an instance's dot-separated hierarchy path (e.g. `game.Workspace.Model.Part`).
pub fn format_full_name(doc: &Document, r: Ref) -> String {
    let chain = ancestor_chain(doc, r);
    if chain.is_empty() {
        return "game".to_string();
    }
    let mut out = String::from("game");
    for inst in chain {
        out.push('.');
        out.push_str(&inst.name);
    }
    out
}

/// Escapes special characters for a double-quoted Luau string literal.
fn escape_luau_str(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Formats a Luau expression resolving `r` from `game` via `:GetService` / `:WaitForChild`.
pub fn format_luau_path(doc: &Document, r: Ref) -> String {
    let chain = ancestor_chain(doc, r);
    let Some((first, rest)) = chain.split_first() else {
        return "game".to_string();
    };
    let mut expr = if rostudio_core::doc::is_service(first.class.as_str()) {
        format!("game:GetService(\"{}\")", escape_luau_str(first.class.as_str()))
    } else {
        format!("game:WaitForChild(\"{}\")", escape_luau_str(&first.name))
    };
    for inst in rest {
        expr.push_str(":WaitForChild(\"");
        expr.push_str(&escape_luau_str(&inst.name));
        expr.push_str("\")");
    }
    expr
}

enum RowAction {
    Toggle(Ref),
    Click(Ref, bool, bool),
    ClearSelection,
    StartRename(Ref),
    Rename(Ref, String),
    Reparent(Vec<Ref>, Ref),
    Insert(&'static str, Ref),
    InsertDialog(Ref, Pos2),
    ImportModel(Ref),
    GroupFolder,
    SaveSelection,
    SaveSelectionLua,
    SaveSelectionToRoblox,
    ExportSelectionObj,
    ExportSelectionGlb,
    Action(&'static str),
    SelectChildren(Ref),
    OpenScript(Ref),
    Notify(String),
    ExpandAll(Ref),
    CollapseAll(Ref),
    CsgUnion,
    CsgIntersect,
    CsgNegate,
    CsgSeparate,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::InstanceBuilder;

    #[test]
    fn search_keeps_the_parent_chain() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let a = doc.insert(ws, InstanceBuilder::new("Folder").with_name("Outer"));
        let b = doc.insert(a, InstanceBuilder::new("Folder").with_name("Inner"));
        let hit = doc.insert(b, InstanceBuilder::new("TextButton").with_name("indexButton"));
        doc.insert(b, InstanceBuilder::new("Folder").with_name("Other"));
        let mut st = ExplorerState::default();
        st.filter = "indexbut".into();
        let (rows, open) = flatten(&doc, &st);
        let refs: Vec<Ref> = rows.iter().map(|r| r.0).collect();
        assert_eq!(refs, vec![ws, a, b, hit]);
        assert_eq!(rows.iter().map(|r| r.1).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert!(open.contains(&ws) && open.contains(&b) && !open.contains(&hit));
        // Cleared: the picked row stays reachable.
        st.filter.clear();
        st.expand_ancestors(&doc, hit);
        assert!(flatten(&doc, &st).0.iter().any(|r| r.0 == hit));
    }

    #[test]
    fn structured_search_prefixes_and_combined_predicates() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let mut attrs = rbx_dom_weak::types::Attributes::new();
        attrs.insert("Damage".into(), rbx_types::Variant::Float64(45.0));
        let turret = doc.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("LaserTurret")
                .with_property(
                    "Tags",
                    rbx_types::Variant::Tags(rbx_types::Tags::from(vec!["Hazard".to_string()])),
                )
                .with_property("Attributes", rbx_types::Variant::Attributes(attrs)),
        );
        let slope = doc.insert(ws, InstanceBuilder::new("WedgePart").with_name("RampMesh"));
        let group = doc.insert(ws, InstanceBuilder::new("Folder").with_name("HazardGroup"));

        let direct = |q: &str| -> Vec<Ref> {
            let mut st = ExplorerState::default();
            st.filter = q.into();
            build_visible_tree(&doc, &st).direct_matches
        };

        assert_eq!(direct("classname:wedge"), vec![slope]);
        assert!(direct("c:part").contains(&turret));
        assert!(direct("c:part").contains(&slope));
        assert!(!direct("c:part").contains(&group));

        let parts = direct("is:basepart");
        assert!(parts.contains(&turret) && parts.contains(&slope) && !parts.contains(&group));

        assert_eq!(direct("tag:hazard"), vec![turret]);
        assert_eq!(direct("attribute:damage"), vec![turret]);
        assert_eq!(direct("attr:Damage"), vec![turret]);
        assert_eq!(direct("is:BasePart tag:hazard attr:damage laser"), vec![turret]);
    }

    #[test]
    fn format_paths_full_name_and_luau_escaping() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let rig = doc.insert(ws, InstanceBuilder::new("Model").with_name("Main Rig"));
        let plate = doc.insert(rig, InstanceBuilder::new("Part").with_name(r#"Panel "1"\A"#));

        assert_eq!(format_full_name(&doc, doc.dom.root_ref()), "game");
        assert_eq!(format_full_name(&doc, ws), "game.Workspace");
        assert_eq!(format_full_name(&doc, plate), r#"game.Workspace.Main Rig.Panel "1"\A"#);

        assert_eq!(format_luau_path(&doc, doc.dom.root_ref()), "game");
        assert_eq!(format_luau_path(&doc, ws), r#"game:GetService("Workspace")"#);
        assert_eq!(
            format_luau_path(&doc, plate),
            r#"game:GetService("Workspace"):WaitForChild("Main Rig"):WaitForChild("Panel "1"\A")"#
        );
    }

    #[test]
    fn export_row_gating_checks_3d_part_presence() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let vehicle = doc.insert(ws, InstanceBuilder::new("Model").with_name("Car"));
        let chassis = doc.insert(vehicle, InstanceBuilder::new("Part").with_name("Chassis"));
        let props = doc.insert(ws, InstanceBuilder::new("Folder").with_name("Props"));
        let barrel = doc.insert(props, InstanceBuilder::new("MeshPart").with_name("Barrel"));
        let empty = doc.insert(ws, InstanceBuilder::new("Folder").with_name("Empty"));
        let code = doc.insert(ws, InstanceBuilder::new("Script").with_name("Main"));
        let mut scene = rostudio_render::scene::Scene::default();
        scene.sync(&mut doc);

        assert!(can_export_explorer_row(&doc, &scene, &[], vehicle, false, false));
        assert!(can_export_explorer_row(&doc, &scene, &[], chassis, false, false));
        assert!(can_export_explorer_row(&doc, &scene, &[], props, false, false));
        assert!(can_export_explorer_row(&doc, &scene, &[], barrel, false, false));
        assert!(!can_export_explorer_row(&doc, &scene, &[], empty, false, false));
        assert!(!can_export_explorer_row(&doc, &scene, &[], code, false, false));
        assert!(can_export_explorer_row(&doc, &scene, &[chassis], empty, false, true));
    }

    #[test]
    fn subtree_expand_and_collapse_toggles_descendants() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let outer = doc.insert(ws, InstanceBuilder::new("Folder").with_name("Outer"));
        let inner = doc.insert(outer, InstanceBuilder::new("Folder").with_name("Inner"));
        let leaf = doc.insert(inner, InstanceBuilder::new("Part").with_name("Leaf"));

        let mut st = ExplorerState::default();
        st.set_subtree_expanded(&doc, outer, true);
        assert!(st.expanded.contains(&outer));
        assert!(st.expanded.contains(&inner));
        assert!(!st.expanded.contains(&leaf));

        st.set_subtree_expanded(&doc, outer, false);
        assert!(!st.expanded.contains(&outer));
        assert!(!st.expanded.contains(&inner));
    }

    #[test]
    fn touch_scroll_mode_never_steals_drag_from_scroll_area() {
        assert_eq!(explorer_row_sense(true), Sense::click());
        assert_eq!(explorer_row_sense(false), Sense::click_and_drag());
        assert_eq!(explorer_scroll_source(true), egui::scroll_area::ScrollSource::ALL);
        assert_eq!(explorer_scroll_source(false), egui::scroll_area::ScrollSource::default());
    }

    #[test]
    fn structured_search_property_operators_and_quoted_values() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let floor = doc.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("FloorTile")
                .with_property("Anchored", rbx_types::Variant::Bool(true))
                .with_property("CanCollide", rbx_types::Variant::Bool(true))
                .with_property("Transparency", rbx_types::Variant::Float32(0.0)),
        );
        let pane = doc.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("GlassPane")
                .with_property("Anchored", rbx_types::Variant::Bool(false))
                .with_property("CanCollide", rbx_types::Variant::Bool(false))
                .with_property("Transparency", rbx_types::Variant::Float32(0.5))
                .with_property(
                    "Tags",
                    rbx_types::Variant::Tags(rbx_types::Tags::from(vec!["Breakable Glass".to_string()])),
                ),
        );
        let barrier = doc.insert(
            ws,
            InstanceBuilder::new("Part")
                .with_name("InvisibleWall")
                .with_property("Anchored", rbx_types::Variant::Bool(true))
                .with_property("CanCollide", rbx_types::Variant::Bool(false))
                .with_property("Transparency", rbx_types::Variant::Float32(0.85)),
        );

        let direct = |q: &str| -> Vec<Ref> {
            let mut st = ExplorerState::default();
            st.filter = q.into();
            build_visible_tree(&doc, &st).direct_matches
        };

        assert!(direct("Anchored=true").contains(&floor));
        assert!(direct("Anchored=true").contains(&barrier));
        assert!(!direct("Anchored=true").contains(&pane));
        assert!(direct("anchored=false").contains(&pane));
        assert!(direct("Transparency>0").contains(&pane));
        assert!(direct("Transparency>=0.5").contains(&pane));
        assert!(!direct("Transparency>0.6").contains(&pane));
        assert!(direct("Transparency>0.6").contains(&barrier));
        assert_eq!(direct("Name=FloorTile"), vec![floor]);
        assert!(!direct("Name!=FloorTile").contains(&floor));
        assert_eq!(direct(r#"tag:"Breakable Glass""#), vec![pane]);
        assert_eq!(direct("is:BasePart Anchored=true Transparency>0"), vec![barrier]);
    }

    #[test]
    fn structured_search_path_globs_and_dotted_literals() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let arena = doc.insert(ws, InstanceBuilder::new("Model").with_name("Arena"));
        let spawn = doc.insert(arena, InstanceBuilder::new("Part").with_name("SpawnPad"));
        let top = doc.insert(ws, InstanceBuilder::new("Part").with_name("Beacon"));
        let tag_dir = doc.insert(ws, InstanceBuilder::new("Folder").with_name("v1.2"));

        let direct = |q: &str| -> Vec<Ref> {
            let mut st = ExplorerState::default();
            st.filter = q.into();
            build_visible_tree(&doc, &st).direct_matches
        };

        let all_ws = direct("Workspace.**");
        assert!(!all_ws.contains(&ws));
        assert!(all_ws.contains(&arena) && all_ws.contains(&spawn) && all_ws.contains(&top));

        let direct_ws = direct("Workspace.*");
        assert!(direct_ws.contains(&arena) && direct_ws.contains(&top) && !direct_ws.contains(&spawn));

        assert_eq!(direct("game.Workspace.Arena.**"), vec![spawn]);
        assert_eq!(direct("Workspace.Arena.** is:BasePart"), vec![spawn]);
        assert_eq!(direct("v1.2"), vec![tag_dir]);
    }

    #[test]
    fn search_history_dedup_and_cap() {
        let mut st = ExplorerState::default();
        st.record_search_history("   ");
        assert!(st.search_history.is_empty());

        for i in 0..10 {
            st.record_search_history(&format!("q{i}"));
        }
        assert_eq!(st.search_history.len(), MAX_SEARCH_HISTORY);
        assert_eq!(st.search_history[0], "q9");
        assert_eq!(st.search_history[MAX_SEARCH_HISTORY - 1], "q2");

        // Re-recording an existing query moves it to the front without duplicating.
        st.record_search_history("q5");
        assert_eq!(st.search_history.len(), MAX_SEARCH_HISTORY);
        assert_eq!(st.search_history[0], "q5");
        assert_eq!(st.search_history.iter().filter(|q| q.as_str() == "q5").count(), 1);
    }

    #[test]
    fn reparent_safety_rejects_cycles_services_and_self_and_supports_undo() {
        let mut doc = Document::new_place();
        let ws = doc.default_parent();
        let folder_a = doc.insert(ws, InstanceBuilder::new("Folder").with_name("FolderA"));
        let folder_b = doc.insert(ws, InstanceBuilder::new("Folder").with_name("FolderB"));
        let child_part = doc.insert(folder_a, InstanceBuilder::new("Part").with_name("Part1"));

        // Services (Workspace) cannot be reparented.
        assert!(!can_reparent_any(&doc, &[ws], folder_a));
        // Self-drop and same-parent drop are rejected.
        assert!(!can_reparent_any(&doc, &[folder_a], folder_a));
        assert!(!can_reparent_any(&doc, &[child_part], folder_a));
        // Cycle (parent into its own descendant) is rejected.
        assert!(!can_reparent_any(&doc, &[folder_a], child_part));
        // Valid reparent into sibling folder is allowed.
        assert!(can_reparent_any(&doc, &[child_part], folder_b));

        assert_eq!(doc.reparent(&[child_part], folder_b), 1);
        assert_eq!(doc.dom.get_by_ref(child_part).unwrap().parent(), folder_b);
        assert!(doc.undo().is_some());
        assert_eq!(doc.dom.get_by_ref(child_part).unwrap().parent(), folder_a);
        assert!(doc.redo().is_some());
        assert_eq!(doc.dom.get_by_ref(child_part).unwrap().parent(), folder_b);
    }
}
