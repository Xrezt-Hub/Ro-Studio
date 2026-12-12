//! The Android app around the rostudio library.
//!
//! `NativeActivity` (declared in manifest.yaml, `android.app.lib_name` =
//! `rostudio_android`) dlopens this library and calls the entry point its
//! `android.app.func_name` meta-data names: [`rostudio_on_create`] here. It
//! hands the activity to android-activity's own `ANativeActivity_onCreate`
//! (the glue, which runs [`android_main`] on its own thread with the
//! `AndroidApp` handle) and then wraps the activity's `onDestroy`
//! (`rostudio::android::lifecycle`), which needs the `ANativeActivity`
//! itself: `AndroidApp` only gives out the Java `Activity` reference.
//! Everything after that is `rostudio::android::run`. An activity created
//! while that one runs (a VIEW intent from a file manager: a new instance
//! per intent) never reaches the glue: `rostudio::android::intent` hands
//! its file to the running editor and finishes it.
//!
//! On non-Android targets only the pure-Rust [`accessibility`] module is
//! compiled so unit tests can run on desktop as well.

pub mod accessibility;

#[cfg(target_os = "android")]
use std::ffi::c_void;

#[cfg(target_os = "android")]
unsafe extern "C" {
    /// android-activity's glue entry (`native_activity::glue`), exported
    /// from this same library.
    fn ANativeActivity_onCreate(activity: *mut c_void, saved_state: *const c_void, saved_state_size: usize);
}

/// The activity's native entry point (`android.app.func_name` in
/// manifest.yaml): the same signature as `ANativeActivity_onCreate`.
///
/// # Safety
/// Called by the framework (NativeActivity.loadNativeCode) on the Java
/// main thread with the live `ANativeActivity` and its saved state.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rostudio_on_create(activity: *mut c_void, saved_state: *const c_void, saved_state_size: usize) {
    // SAFETY: the framework's arguments, passed on unchanged; the glue has
    // filled `activity->callbacks` when it returns, and no callback can
    // run before this returns (they share the main thread).
    unsafe {
        if rostudio::android::intent::second_activity(activity) {
            return;
        }
        ANativeActivity_onCreate(activity, saved_state, saved_state_size);
        rostudio::android::lifecycle::hook(activity);
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: rostudio::android::AndroidApp) {
    rostudio::obsidian_chrome::register_screen_nodes_hook(Box::new(|nodes| {
        let converted: Vec<accessibility::ScreenNode> = nodes
            .iter()
            .map(|n| accessibility::ScreenNode {
                id: n.id,
                parent_id: n.parent_id,
                role: n.role.clone(),
                label: n.label.clone(),
                value: n.value.clone(),
                x: n.x,
                y: n.y,
                w: n.w,
                h: n.h,
                clickable: n.clickable,
                editable: n.editable,
                focused: n.focused,
                checked: n.checked,
            })
            .collect();
        accessibility::update_screen_nodes(converted);
    }));
    rostudio::android::run(app);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeCommitText(
    env: *mut c_void,
    _class: *mut c_void,
    text: *mut c_void,
) {
    unsafe { rostudio::android::ime_bridge::jni_commit_text(env, text) };
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeDelete(
    _env: *mut c_void,
    _class: *mut c_void,
    before: i32,
    after: i32,
) {
    rostudio::android::ime_bridge::on_delete(before, after);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeKey(
    _env: *mut c_void,
    _class: *mut c_void,
    key_code: i32,
    down: u8,
) {
    rostudio::android::ime_bridge::on_key(key_code, down != 0);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeAction(
    _env: *mut c_void,
    _class: *mut c_void,
    action: i32,
) {
    rostudio::android::ime_bridge::on_action(action);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeMoveCursor(
    _env: *mut c_void,
    _class: *mut c_void,
    delta: i32,
) {
    rostudio::android::ime_bridge::on_cursor_move(delta);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeHardwareKey(
    _env: *mut c_void,
    _class: *mut c_void,
    key_code: i32,
    meta_state: i32,
    down: u8,
    repeat: u8,
) {
    rostudio::android::ime_bridge::on_hardware_key(key_code, meta_state, down != 0, repeat != 0);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeMouseCapture(
    _env: *mut c_void,
    _class: *mut c_void,
    action: i32,
    dx: f32,
    dy: f32,
    button_state: i32,
    action_button: i32,
    scroll_x: f32,
    scroll_y: f32,
    abs_x: f32,
    abs_y: f32,
    is_captured: u8,
) {
    rostudio::android::ime_bridge::on_mouse_capture(
        action,
        dx,
        dy,
        button_state,
        action_button,
        scroll_x,
        scroll_y,
        abs_x,
        abs_y,
        is_captured != 0,
    );
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeHardwareMouseDetected(
    _env: *mut c_void,
    _class: *mut c_void,
    active: u8,
) {
    rostudio::android::ime_bridge::on_hardware_mouse_detected(active != 0);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativePointerCaptureChanged(
    _env: *mut c_void,
    _class: *mut c_void,
    has_capture: u8,
) {
    rostudio::android::ime_bridge::on_pointer_capture_changed(has_capture != 0);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeImeVisibility(
    _env: *mut c_void,
    _class: *mut c_void,
    visible: u8,
    bottom_inset_px: i32,
) {
    rostudio::android::ime_bridge::on_ime_visibility(visible != 0, bottom_inset_px);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeDisplayCutoutInsets(
    _env: *mut c_void,
    _class: *mut c_void,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    rostudio::android::ime_bridge::on_display_cutout_insets(left, top, right, bottom);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeOnLifecycle(
    _env: *mut c_void,
    _class: *mut c_void,
    state: i32,
) {
    rostudio::android::lifecycle::on_java_lifecycle(state);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeOnTrimMemory(
    _env: *mut c_void,
    _class: *mut c_void,
    level: i32,
) {
    rostudio::android::lifecycle::on_trim_memory(level);
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeOnSafDocumentCreated(
    env: *mut c_void,
    _class: *mut c_void,
    uri: *mut c_void,
) {
    unsafe { rostudio::android::crash_export::jni_on_saf_document_created(env, uri) };
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeOnSafDocumentOpened(
    env: *mut c_void,
    _class: *mut c_void,
    uri: *mut c_void,
) {
    unsafe { rostudio::android::storage::jni_on_saf_document_opened(env, uri) };
}

/// Returns the current semantic screen-node tree as a JSON array `jstring`.
///
/// # Safety
/// Called by the JVM with a valid `JNIEnv*`.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativeGetScreenNodesJson(
    env: *mut c_void,
    _class: *mut c_void,
) -> *mut c_void {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let json = accessibility::snapshot_json();
        unsafe { accessibility::jni_bridge::new_jstring(env, &json) }
    }))
    .unwrap_or(std::ptr::null_mut())
}

/// Enqueues an Android accessibility action (e.g. `"click"`, `"accessibility_focus"`)
/// for a virtual screen node ID and wakes the Rust UI loop.
///
/// # Safety
/// Called by the JVM with a valid `JNIEnv*` and `jstring`.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_com_logosforge_studios_rostudio_RoStudioActivity_nativePerformAccessibilityAction(
    env: *mut c_void,
    _class: *mut c_void,
    node_id: i32,
    action: *mut c_void,
) -> u8 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(action_str) = (unsafe { accessibility::jni_bridge::read_jstring(env, action) }) else {
            return 0;
        };
        if action_str.is_empty() {
            return 0;
        }
        accessibility::enqueue_action(node_id, action_str);
        rostudio::android::lifecycle::wake();
        1
    }))
    .unwrap_or(0)
}
