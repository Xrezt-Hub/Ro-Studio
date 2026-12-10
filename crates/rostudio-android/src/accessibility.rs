//! Thread-safe semantic screen-node snapshot and accessibility action bridge
//! between Ro-Studio's Vulkan/egui UI and Android's accessibility / screen-context
//! services (`AccessibilityNodeProvider`, `ViewStructure`, `AssistContent`).
//!
//! This module uses only `std` so it compiles and passes unit tests on desktop
//! as well as Android targets.

use std::fmt::Write as _;
use std::sync::{Mutex, RwLock};

/// Maximum number of queued accessibility actions retained before oldest entries
/// are dropped to prevent unbounded growth if the UI loop is paused.
const MAX_PENDING_ACTIONS: usize = 256;

/// A single semantic UI element exposed to Android accessibility and screen
/// awareness services (TalkBack, Assistant / Screen Context, UI Automator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenNode {
    pub id: i32,
    pub parent_id: i32,
    pub role: String,
    pub label: String,
    pub value: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub clickable: bool,
    pub editable: bool,
    pub focused: bool,
    pub checked: Option<bool>,
}

static SCREEN_NODES: RwLock<Vec<ScreenNode>> = RwLock::new(Vec::new());
static PENDING_ACTIONS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

/// Replaces the current semantic screen-node snapshot.
///
/// Intended to be called per-frame or whenever the visible UI tree changes
/// from the editor/egui bridge.
pub fn update_screen_nodes(nodes: Vec<ScreenNode>) {
    let mut guard = SCREEN_NODES.write().unwrap_or_else(|e| e.into_inner());
    *guard = nodes;
}

/// Returns a cloned snapshot of the current semantic screen nodes.
pub fn screen_nodes_snapshot() -> Vec<ScreenNode> {
    SCREEN_NODES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Serializes the current screen-node snapshot as a JSON array for JNI
/// consumption by `RoStudioActivity`.
pub fn snapshot_json() -> String {
    let guard = SCREEN_NODES.read().unwrap_or_else(|e| e.into_inner());
    serialize_nodes_json(&guard)
}

/// Enqueues an accessibility action dispatched from Android (for example
/// `"click"` or `"accessibility_focus"`) for the Rust UI loop to consume.
pub fn enqueue_action(node_id: i32, action: String) {
    if action.is_empty() {
        return;
    }
    let mut queue = PENDING_ACTIONS.lock().unwrap_or_else(|e| e.into_inner());
    if queue.len() >= MAX_PENDING_ACTIONS {
        let excess = queue.len() + 1 - MAX_PENDING_ACTIONS;
        queue.drain(0..excess);
    }
    queue.push((node_id, action));
}

/// Drains and returns all pending accessibility actions in FIFO order.
pub fn drain_actions() -> Vec<(i32, String)> {
    let mut queue = PENDING_ACTIONS.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *queue)
}

/// Serializes a slice of [`ScreenNode`] values to an RFC 8259 JSON array.
pub fn serialize_nodes_json(nodes: &[ScreenNode]) -> String {
    let mut out = String::with_capacity(nodes.len().saturating_mul(160) + 2);
    out.push('[');
    for (idx, node) in nodes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        let _ = write!(out, "{}", node.id);
        out.push_str(",\"parent_id\":");
        let _ = write!(out, "{}", node.parent_id);
        out.push_str(",\"role\":");
        push_json_string(&mut out, &node.role);
        out.push_str(",\"label\":");
        push_json_string(&mut out, &node.label);
        out.push_str(",\"value\":");
        push_json_string(&mut out, &node.value);
        out.push_str(",\"x\":");
        let _ = write!(out, "{}", node.x);
        out.push_str(",\"y\":");
        let _ = write!(out, "{}", node.y);
        out.push_str(",\"w\":");
        let _ = write!(out, "{}", node.w);
        out.push_str(",\"h\":");
        let _ = write!(out, "{}", node.h);
        out.push_str(",\"clickable\":");
        out.push_str(if node.clickable { "true" } else { "false" });
        out.push_str(",\"editable\":");
        out.push_str(if node.editable { "true" } else { "false" });
        out.push_str(",\"focused\":");
        out.push_str(if node.focused { "true" } else { "false" });
        out.push_str(",\"checked\":");
        match node.checked {
            Some(true) => out.push_str("true"),
            Some(false) => out.push_str("false"),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push(']');
    out
}

fn push_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Raw JNI helpers using standard JNI 1.1 `JNINativeInterface` vtable slots
/// (`NewString` = 163, `GetStringLength` = 164, `GetStringChars` = 165,
/// `ReleaseStringChars` = 166) with UTF-16 so supplementary Unicode characters
/// never trigger ART CheckJNI Modified-UTF-8 faults.
#[cfg(target_os = "android")]
pub(crate) mod jni_bridge {
    use std::ffi::c_void;

    const JNI_SLOT_NEW_STRING: usize = 163;
    const JNI_SLOT_GET_STRING_LENGTH: usize = 164;
    const JNI_SLOT_GET_STRING_CHARS: usize = 165;
    const JNI_SLOT_RELEASE_STRING_CHARS: usize = 166;

    type RawJniEnv = *mut *const *const c_void;
    type NewStringFn = unsafe extern "C" fn(RawJniEnv, *const u16, i32) -> *mut c_void;
    type GetStringLengthFn = unsafe extern "C" fn(RawJniEnv, *mut c_void) -> i32;
    type GetStringCharsFn = unsafe extern "C" fn(RawJniEnv, *mut c_void, *mut u8) -> *const u16;
    type ReleaseStringCharsFn = unsafe extern "C" fn(RawJniEnv, *mut c_void, *const u16);

    /// Allocates a Java `String` (`jstring`) from a Rust `&str`.
    ///
    /// # Safety
    /// `env` must be a valid `JNIEnv*` for the current JVM thread.
    pub unsafe fn new_jstring(env: *mut c_void, text: &str) -> *mut c_void {
        if env.is_null() {
            return std::ptr::null_mut();
        }
        let env_ptr = env as RawJniEnv;
        let vtable = unsafe { *env_ptr };
        if vtable.is_null() {
            return std::ptr::null_mut();
        }
        let fn_ptr = unsafe { *vtable.add(JNI_SLOT_NEW_STRING) };
        if fn_ptr.is_null() {
            return std::ptr::null_mut();
        }
        let new_string: NewStringFn = unsafe { std::mem::transmute(fn_ptr) };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let len = i32::try_from(utf16.len()).unwrap_or(i32::MAX);
        unsafe { new_string(env_ptr, utf16.as_ptr(), len) }
    }

    /// Reads a Java `String` (`jstring`) into a Rust `String`.
    ///
    /// # Safety
    /// `env` must be a valid `JNIEnv*` and `jstr` must be a valid `jstring`
    /// (or null, in which case `None` is returned).
    pub unsafe fn read_jstring(env: *mut c_void, jstr: *mut c_void) -> Option<String> {
        if env.is_null() || jstr.is_null() {
            return None;
        }
        let env_ptr = env as RawJniEnv;
        let vtable = unsafe { *env_ptr };
        if vtable.is_null() {
            return None;
        }
        let get_len_ptr = unsafe { *vtable.add(JNI_SLOT_GET_STRING_LENGTH) };
        let get_chars_ptr = unsafe { *vtable.add(JNI_SLOT_GET_STRING_CHARS) };
        let rel_chars_ptr = unsafe { *vtable.add(JNI_SLOT_RELEASE_STRING_CHARS) };
        if get_len_ptr.is_null() || get_chars_ptr.is_null() || rel_chars_ptr.is_null() {
            return None;
        }
        let get_len: GetStringLengthFn = unsafe { std::mem::transmute(get_len_ptr) };
        let get_chars: GetStringCharsFn = unsafe { std::mem::transmute(get_chars_ptr) };
        let rel_chars: ReleaseStringCharsFn = unsafe { std::mem::transmute(rel_chars_ptr) };

        let len = unsafe { get_len(env_ptr, jstr) };
        if len <= 0 {
            return Some(String::new());
        }
        let raw = unsafe { get_chars(env_ptr, jstr, std::ptr::null_mut()) };
        if raw.is_null() {
            return None;
        }
        let slice = unsafe { std::slice::from_raw_parts(raw, len as usize) };
        let result = String::from_utf16_lossy(slice);
        unsafe { rel_chars(env_ptr, jstr, raw) };
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn sample_node(id: i32, parent_id: i32, role: &str, label: &str) -> ScreenNode {
        ScreenNode {
            id,
            parent_id,
            role: role.to_string(),
            label: label.to_string(),
            value: String::new(),
            x: 10,
            y: 20,
            w: 120,
            h: 44,
            clickable: true,
            editable: false,
            focused: false,
            checked: None,
        }
    }

    #[test]
    fn update_and_snapshot_json_roundtrips_fields() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        update_screen_nodes(vec![
            ScreenNode {
                id: 1,
                parent_id: -1,
                role: "button".to_string(),
                label: "Play \"Demo\"\nLine\\2".to_string(),
                value: "Ready".to_string(),
                x: 12,
                y: 34,
                w: 200,
                h: 64,
                clickable: true,
                editable: false,
                focused: true,
                checked: Some(true),
            },
            ScreenNode {
                id: 2,
                parent_id: 1,
                role: "checkbox".to_string(),
                label: "Enable\tGrid".to_string(),
                value: String::new(),
                x: 20,
                y: 110,
                w: 80,
                h: 40,
                clickable: true,
                editable: false,
                focused: false,
                checked: Some(false),
            },
            sample_node(3, -1, "label", "Status"),
        ]);

        let json = snapshot_json();
        assert!(json.starts_with('[') && json.ends_with(']'));
        assert!(json.contains("\"id\":1,\"parent_id\":-1,\"role\":\"button\""));
        assert!(json.contains("\"label\":\"Play \\\"Demo\\\"\\nLine\\\\2\""));
        assert!(json.contains("\"value\":\"Ready\""));
        assert!(json.contains("\"x\":12,\"y\":34,\"w\":200,\"h\":64"));
        assert!(json.contains("\"clickable\":true,\"editable\":false,\"focused\":true,\"checked\":true"));
        assert!(json.contains("\"label\":\"Enable\\tGrid\""));
        assert!(json.contains("\"checked\":false"));
        assert!(json.contains("\"id\":3,\"parent_id\":-1,\"role\":\"label\",\"label\":\"Status\""));
        assert!(json.contains("\"checked\":null"));

        update_screen_nodes(Vec::new());
        assert_eq!(snapshot_json(), "[]");
    }

    #[test]
    fn action_queue_enqueues_and_drains_fifo() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _ = drain_actions();

        enqueue_action(10, "click".to_string());
        enqueue_action(20, "accessibility_focus".to_string());
        enqueue_action(30, String::new()); // ignored

        let drained = drain_actions();
        assert_eq!(
            drained,
            vec![
                (10, "click".to_string()),
                (20, "accessibility_focus".to_string()),
            ]
        );
        assert!(drain_actions().is_empty());
    }

    #[test]
    fn json_escapes_control_characters() {
        let mut node = sample_node(7, -1, "textfield", "Ctrl\u{0007}Test");
        node.editable = true;
        let json = serialize_nodes_json(&[node]);
        assert!(json.contains("\"label\":\"Ctrl\\u0007Test\""));
        assert!(json.contains("\"editable\":true"));
    }
}
