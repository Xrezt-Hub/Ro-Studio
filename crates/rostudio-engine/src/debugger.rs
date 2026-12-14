//! Live Luau script debugger built on the standard Luau C debug API
//! (`lua_Callbacks::debugbreak`, `lua_Callbacks::debugstep`, `lua_breakpoint`,
//! `lua_singlestep`, `lua_getinfo`, `lua_getlocal`).
//!
//! Architecture & safety invariants:
//! - Fast path: checking whether debugging is active costs one relaxed atomic load.
//! - UI-thread safety: execution only ever blocks on threads explicitly registered
//!   as Play workers (`set_worker_thread(true)`) matching the active session epoch.
//! - Unblock guarantee: `abort_pause()` advances the session epoch, flags abort,
//!   and broadcasts on the pause condvar so stopping Play never deadlocks.
//! - Non-reentrant inspection: local values are formatted directly from Luau stack
//!   slots without invoking `__tostring` or mutating the Lua stack.
//! - Profiler coexistence: `lua_singlestep(L, 0)` is only called when this thread
//!   enabled single-stepping for debugging, leaving external profiler stepping intact.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, c_char, c_int};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use mlua::{Function, Lua, ffi};

// =============================================================================
// Public Data Model
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAction {
    Continue,
    StepOver,
    StepInto,
    StepOut,
    Abort,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVar {
    pub name: String,
    pub value: String,
    pub ty: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFrame {
    pub level: i32,
    pub source: String,
    pub name: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct PauseSnapshot {
    pub source: String,
    pub line: usize,
    pub stack: Vec<StackFrame>,
    pub locals: Vec<LocalVar>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakpointEntry {
    pub source: String,
    pub line: usize,
    pub enabled: bool,
}

// =============================================================================
// Thread-Local Worker Context
// =============================================================================

#[derive(Default)]
struct WorkerContext {
    is_worker: bool,
    session_epoch: u64,
    paused_ms: u64,
    owns_singlestep: bool,
}

thread_local! {
    static WORKER_CTX: RefCell<WorkerContext> = RefCell::new(WorkerContext::default());
}

/// Marks whether the calling thread is a Play worker eligible to pause at breakpoints.
pub fn set_worker_thread(on: bool) {
    let epoch = hub().session_epoch.load(Ordering::Acquire);
    WORKER_CTX.with(|cell| {
        let mut ctx = cell.borrow_mut();
        ctx.is_worker = on;
        if on {
            ctx.session_epoch = epoch;
        }
    });
}

/// Returns true if the calling thread is marked as a Play worker.
#[inline]
pub fn is_worker_thread() -> bool {
    WORKER_CTX.with(|cell| cell.borrow().is_worker)
}

/// Returns and resets accumulated wall-clock time spent paused on this thread
/// so script timeout budgets can exclude debugger pause time.
pub fn take_paused_duration() -> Duration {
    let ms = WORKER_CTX.with(|cell| {
        let mut ctx = cell.borrow_mut();
        let elapsed = ctx.paused_ms;
        ctx.paused_ms = 0;
        elapsed
    });
    Duration::from_millis(ms)
}

#[inline]
fn is_active_worker() -> bool {
    let current_epoch = hub().session_epoch.load(Ordering::Acquire);
    WORKER_CTX.with(|cell| {
        let ctx = cell.borrow();
        ctx.is_worker && ctx.session_epoch == current_epoch
    })
}

// =============================================================================
// Internal Debugger Hub (Breakpoints, Step Plan, Pause Barrier)
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepPlan {
    Running,
    Into,
    Over { frame_depth: i32, start_line: i32 },
    Out { target_depth: i32 },
}

impl StepPlan {
    /// Evaluates whether a `debugstep` callback at `(depth, line)` satisfies
    /// the current stepping target.
    fn should_halt(self, depth: i32, line: i32) -> bool {
        if line <= 0 {
            return false;
        }
        match self {
            StepPlan::Running => false,
            StepPlan::Into => true,
            StepPlan::Over {
                frame_depth,
                start_line,
            } => depth < frame_depth || (depth == frame_depth && line != start_line),
            StepPlan::Out { target_depth } => depth <= target_depth,
        }
    }
}

#[derive(Default)]
struct BreakpointTable {
    /// Sorted map of normalized script path -> (1-based line -> enabled flag).
    by_source: BTreeMap<String, BTreeMap<usize, bool>>,
}

impl BreakpointTable {
    fn has_enabled(&self) -> bool {
        self.by_source
            .values()
            .any(|lines| lines.values().any(|&enabled| enabled))
    }

    fn toggle(&mut self, source: String, line: usize) -> bool {
        let lines = self.by_source.entry(source.clone()).or_default();
        let inserted = if lines.contains_key(&line) {
            lines.remove(&line);
            false
        } else {
            lines.insert(line, true);
            true
        };
        if lines.is_empty() {
            self.by_source.remove(&source);
        }
        inserted
    }

    fn set_enabled(&mut self, source: &str, line: usize, enabled: bool) -> bool {
        if let Some(lines) = self.by_source.get_mut(source) {
            if let Some(slot) = lines.get_mut(&line) {
                *slot = enabled;
                return true;
            }
        }
        false
    }

    fn remove(&mut self, source: &str, line: usize) -> bool {
        let Some(lines) = self.by_source.get_mut(source) else {
            return false;
        };
        let existed = lines.remove(&line).is_some();
        if lines.is_empty() {
            self.by_source.remove(source);
        }
        existed
    }

    fn set_all_enabled(&mut self, enabled: bool) {
        for lines in self.by_source.values_mut() {
            for slot in lines.values_mut() {
                *slot = enabled;
            }
        }
    }

    fn clear(&mut self) {
        self.by_source.clear();
    }

    fn all_entries(&self) -> Vec<BreakpointEntry> {
        let mut entries = Vec::new();
        for (source, lines) in &self.by_source {
            for (&line, &enabled) in lines {
                entries.push(BreakpointEntry {
                    source: source.clone(),
                    line,
                    enabled,
                });
            }
        }
        entries
    }

    fn enabled_lines_for(&self, source: &str) -> BTreeSet<usize> {
        self.by_source
            .get(source)
            .map(|lines| {
                lines
                    .iter()
                    .filter_map(|(&line, &enabled)| enabled.then_some(line))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn lines_with_state_for(&self, source: &str) -> BTreeMap<usize, bool> {
        self.by_source.get(source).cloned().unwrap_or_default()
    }

    fn is_enabled_for_any_alias(&self, normalized_source: &str, line: usize) -> bool {
        for candidate in starter_clone_candidates(normalized_source) {
            if self
                .by_source
                .get(&candidate)
                .and_then(|lines| lines.get(&line))
                .copied()
                .unwrap_or(false)
            {
                return true;
            }
        }
        false
    }

    fn enabled_lines_for_aliases(&self, normalized_source: &str) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        for candidate in starter_clone_candidates(normalized_source) {
            if let Some(lines) = self.by_source.get(&candidate) {
                for (&line, &enabled) in lines {
                    if enabled {
                        result.insert(line);
                    }
                }
            }
        }
        result
    }
}

struct BarrierState {
    suspended: Option<PauseSnapshot>,
    pending_action: Option<StepAction>,
    step_plan: StepPlan,
}

struct DebugHub {
    session_epoch: AtomicU64,
    any_enabled: AtomicBool,
    bp_revision: AtomicU64,
    paused_flag: AtomicBool,
    abort_flag: AtomicBool,
    break_on_next: AtomicBool,
    breakpoints: RwLock<BreakpointTable>,
    barrier_mu: Mutex<BarrierState>,
    barrier_cv: Condvar,
}

fn hub() -> &'static DebugHub {
    static HUB: OnceLock<DebugHub> = OnceLock::new();
    HUB.get_or_init(|| DebugHub {
        session_epoch: AtomicU64::new(1),
        any_enabled: AtomicBool::new(false),
        bp_revision: AtomicU64::new(1),
        paused_flag: AtomicBool::new(false),
        abort_flag: AtomicBool::new(false),
        break_on_next: AtomicBool::new(false),
        breakpoints: RwLock::new(BreakpointTable::default()),
        barrier_mu: Mutex::new(BarrierState {
            suspended: None,
            pending_action: None,
            step_plan: StepPlan::Running,
        }),
        barrier_cv: Condvar::new(),
    })
}

impl DebugHub {
    fn publish_bp_change(&self, table: &BreakpointTable) {
        self.any_enabled
            .store(table.has_enabled(), Ordering::Release);
        self.bp_revision.fetch_add(1, Ordering::AcqRel);
    }
}

// =============================================================================
// Source Normalization & Starter Clone Resolution
// =============================================================================

/// Normalizes a Luau chunk name or DataModel script path into a canonical key.
pub fn normalize_source(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_eq = trimmed.strip_prefix('=').unwrap_or(trimmed);
    let without_at = without_eq.strip_prefix('@').unwrap_or(without_eq);
    let without_game = without_at.strip_prefix("game.").unwrap_or(without_at);
    without_game.to_string()
}

/// Maps runtime-cloned script paths under `Players.<Name>` or `Workspace.<Char>`
/// back to their edit-time `Starter*` container counterparts.
fn starter_clone_candidates(normalized: &str) -> Vec<String> {
    let mut candidates = Vec::with_capacity(2);
    candidates.push(normalized.to_string());

    if let Some(after_players) = normalized.strip_prefix("Players.") {
        if let Some((_, player_child)) = after_players.split_once('.') {
            if let Some(rel) = player_child.strip_prefix("PlayerScripts.") {
                candidates.push(format!("StarterPlayer.StarterPlayerScripts.{rel}"));
            } else if let Some(rel) = player_child.strip_prefix("PlayerGui.") {
                candidates.push(format!("StarterGui.{rel}"));
            } else if let Some(rel) = player_child.strip_prefix("Backpack.") {
                candidates.push(format!("StarterPack.{rel}"));
            }
        }
    } else if let Some(after_workspace) = normalized.strip_prefix("Workspace.") {
        if let Some((_, char_child)) = after_workspace.split_once('.') {
            candidates.push(format!("StarterPlayer.StarterCharacterScripts.{char_child}"));
        }
    }

    candidates
}

/// Checks whether a runtime pause source matches an editor script path,
/// accounting for dot-delimited suffixes and `Starter*` runtime clones.
pub fn source_matches(snap_source: &str, editor_source: &str) -> bool {
    if snap_source.is_empty() || editor_source.is_empty() {
        return false;
    }
    let norm_snap = normalize_source(snap_source);
    let norm_editor = normalize_source(editor_source);
    if norm_snap.is_empty() || norm_editor.is_empty() {
        return false;
    }

    let editor_suffix = format!(".{norm_editor}");
    for cand in starter_clone_candidates(&norm_snap) {
        if cand == norm_editor || cand.ends_with(&editor_suffix) {
            return true;
        }
        if norm_editor.len() > cand.len()
            && norm_editor.ends_with(&cand)
            && norm_editor.as_bytes()[norm_editor.len() - cand.len() - 1] == b'.'
        {
            return true;
        }
    }
    false
}

// =============================================================================
// Public Breakpoint & Session Control API
// =============================================================================

#[inline]
pub fn has_any_breakpoints() -> bool {
    let h = hub();
    h.any_enabled.load(Ordering::Relaxed) || h.break_on_next.load(Ordering::Relaxed)
}

#[inline]
pub fn bp_version() -> u64 {
    hub().bp_revision.load(Ordering::Relaxed)
}

#[inline]
pub fn is_paused() -> bool {
    hub().paused_flag.load(Ordering::Acquire)
}

pub fn toggle_breakpoint(source: &str, line: usize) -> bool {
    if line == 0 {
        return false;
    }
    let key = normalize_source(source);
    let h = hub();
    let mut table = h.breakpoints.write().unwrap_or_else(|e| e.into_inner());
    let added = table.toggle(key, line);
    h.publish_bp_change(&table);
    added
}

pub fn set_breakpoint_enabled(source: &str, line: usize, enabled: bool) -> bool {
    let key = normalize_source(source);
    let h = hub();
    let mut table = h.breakpoints.write().unwrap_or_else(|e| e.into_inner());
    let changed = table.set_enabled(&key, line, enabled);
    if changed {
        h.publish_bp_change(&table);
    }
    changed
}

pub fn remove_breakpoint(source: &str, line: usize) -> bool {
    let key = normalize_source(source);
    let h = hub();
    let mut table = h.breakpoints.write().unwrap_or_else(|e| e.into_inner());
    let removed = table.remove(&key, line);
    if removed {
        h.publish_bp_change(&table);
    }
    removed
}

pub fn set_all_breakpoints_enabled(enabled: bool) {
    let h = hub();
    let mut table = h.breakpoints.write().unwrap_or_else(|e| e.into_inner());
    table.set_all_enabled(enabled);
    h.publish_bp_change(&table);
}

pub fn all_breakpoints() -> Vec<BreakpointEntry> {
    let table = hub()
        .breakpoints
        .read()
        .unwrap_or_else(|e| e.into_inner());
    table.all_entries()
}

pub fn breakpoints_for(source: &str) -> BTreeSet<usize> {
    let key = normalize_source(source);
    let table = hub()
        .breakpoints
        .read()
        .unwrap_or_else(|e| e.into_inner());
    table.enabled_lines_for(&key)
}

pub fn breakpoints_with_state_for(source: &str) -> BTreeMap<usize, bool> {
    let key = normalize_source(source);
    let table = hub()
        .breakpoints
        .read()
        .unwrap_or_else(|e| e.into_inner());
    table.lines_with_state_for(&key)
}

pub fn clear_all_breakpoints() {
    let h = hub();
    let mut table = h.breakpoints.write().unwrap_or_else(|e| e.into_inner());
    table.clear();
    h.any_enabled.store(false, Ordering::Release);
    h.bp_revision.fetch_add(1, Ordering::AcqRel);
}

/// Requests the Play worker to pause on the next executed Luau line.
pub fn request_pause_next() {
    hub().break_on_next.store(true, Ordering::Release);
}

/// Returns a clone of the current pause snapshot if a worker is suspended.
pub fn pause_snapshot() -> Option<PauseSnapshot> {
    hub()
        .barrier_mu
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .suspended
        .clone()
}

/// Resumes a paused Play worker with the specified stepping command.
pub fn resume(action: StepAction) {
    let h = hub();
    let mut state = h.barrier_mu.lock().unwrap_or_else(|e| e.into_inner());
    if state.suspended.is_some() {
        state.pending_action = Some(action);
        h.barrier_cv.notify_all();
    }
}

/// Immediately releases any paused worker and prevents new pauses while stopping Play.
pub fn abort_pause() {
    let h = hub();
    h.session_epoch.fetch_add(1, Ordering::AcqRel);
    h.abort_flag.store(true, Ordering::Release);
    h.break_on_next.store(false, Ordering::Release);
    WORKER_CTX.with(|cell| cell.borrow_mut().owns_singlestep = false);

    let mut state = h.barrier_mu.lock().unwrap_or_else(|e| e.into_inner());
    state.step_plan = StepPlan::Running;
    state.pending_action = Some(StepAction::Abort);
    state.suspended = None;
    h.paused_flag.store(false, Ordering::Release);
    h.barrier_cv.notify_all();
}

/// Resets pause/abort state at the start of a new Play session on the worker thread.
pub fn reset_for_play() {
    let h = hub();
    let next_epoch = h.session_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    WORKER_CTX.with(|cell| {
        let mut ctx = cell.borrow_mut();
        ctx.session_epoch = next_epoch;
        ctx.owns_singlestep = false;
        ctx.paused_ms = 0;
    });
    h.abort_flag.store(false, Ordering::Release);
    h.break_on_next.store(false, Ordering::Release);

    let mut state = h.barrier_mu.lock().unwrap_or_else(|e| e.into_inner());
    state.step_plan = StepPlan::Running;
    state.pending_action = None;
    state.suspended = None;
    h.paused_flag.store(false, Ordering::Release);
}

// =============================================================================
// Luau VM Hook Attachment & Breakpoint Arming
// =============================================================================

/// Registers `debugbreak` and `debugstep` handlers on the given Luau VM callbacks table.
pub fn attach(_lua: &Lua, callbacks: *mut ffi::lua_Callbacks) {
    if callbacks.is_null() {
        return;
    }
    unsafe {
        (*callbacks).debugbreak = Some(luau_debug_break);
        (*callbacks).debugstep = Some(luau_debug_step);
    }
}

/// Clears `debugbreak` and `debugstep` handlers before a Luau VM is destroyed.
pub fn detach(callbacks: usize) {
    if callbacks == 0 {
        return;
    }
    unsafe {
        let cb = callbacks as *mut ffi::lua_Callbacks;
        (*cb).debugbreak = None;
        (*cb).debugstep = None;
    }
}

/// Arms single-stepping on the current Luau VM if the user clicked Pause.
pub fn arm_pause_next_if_requested(lua: &Lua) {
    if hub().break_on_next.load(Ordering::Acquire) && is_active_worker() {
        WORKER_CTX.with(|cell| cell.borrow_mut().owns_singlestep = true);
        unsafe {
            let _ = lua.exec_raw::<()>((), |state| {
                ffi::lua_singlestep(state, 1);
            });
        }
    }
}

/// Installs all enabled breakpoints matching `source` (or its `Starter*` alias)
/// onto a compiled Luau function via `lua_breakpoint`.
pub fn arm_function_breakpoints(lua: &Lua, func: &Function, source: &str) {
    let h = hub();
    if !h.any_enabled.load(Ordering::Relaxed) {
        return;
    }
    let norm = normalize_source(source);
    let lines = {
        let table = h.breakpoints.read().unwrap_or_else(|e| e.into_inner());
        table.enabled_lines_for_aliases(&norm)
    };
    if lines.is_empty() {
        return;
    }
    let enable_step_vm = is_active_worker();
    unsafe {
        let _ = lua.exec_raw::<()>(func.clone(), |state| {
            for &line in &lines {
                let _ = ffi::lua_breakpoint(state, -1, line as c_int, 1);
            }
            if enable_step_vm {
                // Luau specializes luau_execute<SingleStep> on entry; enabling
                // singlestep while breakpoints are armed lets Step Over/Into/Out
                // take effect immediately after resuming from a synchronous break.
                ffi::lua_singlestep(state, 1);
            }
        });
    }
}

// =============================================================================
// Non-Reentrant Luau Stack & Locals Inspection
// =============================================================================

const MAX_STACK_FRAMES: c_int = 32;
const MAX_LOCAL_SLOTS: c_int = 48;
const MAX_STRING_PREVIEW_BYTES: usize = 96;

unsafe fn read_cstr(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

/// Formats a Luau value at stack index `idx` without triggering metamethods
/// or mutating the stack slot.
unsafe fn describe_slot(state: *mut ffi::lua_State, idx: c_int) -> (String, String) {
    let kind = ffi::lua_type(state, idx);
    let type_name = read_cstr(ffi::lua_typename(state, kind));

    let display = match kind {
        ffi::LUA_TNIL => "nil".to_string(),
        ffi::LUA_TBOOLEAN => {
            if ffi::lua_toboolean(state, idx) != 0 {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        ffi::LUA_TNUMBER => {
            let mut is_num: c_int = 0;
            let num = ffi::lua_tonumberx(state, idx, &mut is_num);
            if num.is_finite() && num.fract() == 0.0 && num.abs() < 1e15 {
                format!("{}", num as i64)
            } else if num.is_finite() {
                format!("{num:.4}")
            } else {
                format!("{num}")
            }
        }
        ffi::LUA_TSTRING => {
            let mut byte_len: usize = 0;
            let ptr = ffi::lua_tolstring(state, idx, &mut byte_len);
            if ptr.is_null() {
                "\"\"".to_string()
            } else {
                let preview_len = byte_len.min(MAX_STRING_PREVIEW_BYTES);
                let raw = std::slice::from_raw_parts(ptr as *const u8, preview_len);
                let text = String::from_utf8_lossy(raw);
                if byte_len > MAX_STRING_PREVIEW_BYTES {
                    format!("\"{text}…\" ({byte_len}B)")
                } else {
                    format!("\"{text}\"")
                }
            }
        }
        ffi::LUA_TTABLE => "table".to_string(),
        ffi::LUA_TFUNCTION => "function".to_string(),
        ffi::LUA_TUSERDATA => "userdata".to_string(),
        ffi::LUA_TTHREAD => "thread".to_string(),
        _ => type_name.clone(),
    };

    (display, type_name)
}

unsafe fn query_top_location(
    state: *mut ffi::lua_State,
    ar: *mut ffi::lua_Debug,
) -> (String, usize) {
    let mut info: ffi::lua_Debug = std::mem::zeroed();
    let what = b"sl\0".as_ptr() as *const c_char;
    if ffi::lua_getinfo(state, 0, what, &mut info) != 0 {
        let src = normalize_source(&read_cstr(info.source));
        let line = if !ar.is_null() && (*ar).currentline > 0 {
            (*ar).currentline as usize
        } else {
            info.currentline.max(1) as usize
        };
        return (src, line);
    }
    let fallback_line = if !ar.is_null() {
        (*ar).currentline.max(1) as usize
    } else {
        1
    };
    (String::new(), fallback_line)
}

unsafe fn collect_pause_snapshot(
    state: *mut ffi::lua_State,
    top_source: String,
    top_line: usize,
) -> PauseSnapshot {
    let depth = ffi::lua_stackdepth(state).clamp(0, MAX_STACK_FRAMES);
    let mut stack = Vec::with_capacity(depth as usize);
    let what = b"sln\0".as_ptr() as *const c_char;

    for level in 0..depth {
        let mut ar: ffi::lua_Debug = std::mem::zeroed();
        if ffi::lua_getinfo(state, level, what, &mut ar) == 0 {
            break;
        }
        let raw_src = normalize_source(&read_cstr(ar.source));
        let raw_name = read_cstr(ar.name);
        let line = ar.currentline.max(0) as usize;
        stack.push(StackFrame {
            level,
            source: if raw_src.is_empty() {
                top_source.clone()
            } else {
                raw_src
            },
            name: if raw_name.is_empty() {
                "<chunk>".to_string()
            } else {
                raw_name
            },
            line,
        });
    }

    let mut locals = Vec::new();
    let saved_top = ffi::lua_gettop(state);
    for slot in 1..=MAX_LOCAL_SLOTS {
        let name_ptr = ffi::lua_getlocal(state, 0, slot);
        if name_ptr.is_null() {
            break;
        }
        let name = read_cstr(name_ptr);
        let (value, ty) = describe_slot(state, -1);
        ffi::lua_settop(state, saved_top);
        if !name.starts_with('(') {
            locals.push(LocalVar { name, value, ty });
        }
    }
    ffi::lua_settop(state, saved_top);

    PauseSnapshot {
        source: top_source,
        line: top_line,
        stack,
        locals,
    }
}

// =============================================================================
// Pause Barrier & Luau C Callbacks
// =============================================================================

unsafe fn suspend_worker(state: *mut ffi::lua_State, ar: *mut ffi::lua_Debug) {
    let h = hub();
    if h.abort_flag.load(Ordering::Acquire) || !is_active_worker() {
        return;
    }

    let (source, line) = query_top_location(state, ar);
    let depth = ffi::lua_stackdepth(state);
    let snapshot = collect_pause_snapshot(state, source, line);

    let pause_started = Instant::now();
    let chosen_action = {
        let mut guard = h.barrier_mu.lock().unwrap_or_else(|e| e.into_inner());
        if h.abort_flag.load(Ordering::Acquire) || !is_active_worker() {
            StepAction::Abort
        } else {
            guard.suspended = Some(snapshot);
            guard.pending_action = None;
            h.paused_flag.store(true, Ordering::Release);

            let action = loop {
                if h.abort_flag.load(Ordering::Acquire) || !is_active_worker() {
                    break StepAction::Abort;
                }
                if let Some(cmd) = guard.pending_action.take() {
                    break cmd;
                }
                let (next_guard, _) = h
                    .barrier_cv
                    .wait_timeout(guard, Duration::from_millis(50))
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
            };

            guard.suspended = None;
            h.paused_flag.store(false, Ordering::Release);
            action
        }
    };

    let elapsed_ms = pause_started.elapsed().as_millis() as u64;
    WORKER_CTX.with(|cell| {
        let mut ctx = cell.borrow_mut();
        ctx.paused_ms = ctx.paused_ms.saturating_add(elapsed_ms);
    });

    let next_plan = match chosen_action {
        StepAction::Continue | StepAction::Abort => StepPlan::Running,
        StepAction::StepInto => StepPlan::Into,
        StepAction::StepOver => StepPlan::Over {
            frame_depth: depth,
            start_line: line as i32,
        },
        StepAction::StepOut => StepPlan::Out {
            target_depth: (depth - 1).max(0),
        },
    };

    {
        let mut guard = h.barrier_mu.lock().unwrap_or_else(|e| e.into_inner());
        guard.step_plan = next_plan;
    }

    if next_plan == StepPlan::Running {
        let was_stepping = WORKER_CTX.with(|cell| {
            let mut ctx = cell.borrow_mut();
            std::mem::replace(&mut ctx.owns_singlestep, false)
        });
        if was_stepping {
            ffi::lua_singlestep(state, 0);
        }
    } else {
        WORKER_CTX.with(|cell| cell.borrow_mut().owns_singlestep = true);
        ffi::lua_singlestep(state, 1);
    }
}

unsafe extern "C-unwind" fn luau_debug_break(
    state: *mut ffi::lua_State,
    ar: *mut ffi::lua_Debug,
) {
    let h = hub();
    if h.abort_flag.load(Ordering::Relaxed) || !is_active_worker() {
        return;
    }
    let (src, line) = query_top_location(state, ar);
    let bp_hit = h
        .breakpoints
        .read()
        .map(|table| table.is_enabled_for_any_alias(&src, line))
        .unwrap_or(false);
    if !bp_hit && !h.break_on_next.swap(false, Ordering::AcqRel) {
        return;
    }
    suspend_worker(state, ar);
}

unsafe extern "C-unwind" fn luau_debug_step(
    state: *mut ffi::lua_State,
    ar: *mut ffi::lua_Debug,
) {
    let h = hub();
    if h.abort_flag.load(Ordering::Relaxed) || !is_active_worker() {
        let was_stepping = WORKER_CTX.with(|cell| {
            let mut ctx = cell.borrow_mut();
            std::mem::replace(&mut ctx.owns_singlestep, false)
        });
        if was_stepping {
            ffi::lua_singlestep(state, 0);
        }
        return;
    }

    if h.break_on_next.swap(false, Ordering::AcqRel) {
        suspend_worker(state, ar);
        return;
    }

    let owns_step = WORKER_CTX.with(|cell| cell.borrow().owns_singlestep);
    if !owns_step {
        // Single-stepping was enabled by another subsystem (e.g. exact profiler).
        return;
    }

    let plan = h
        .barrier_mu
        .lock()
        .map(|g| g.step_plan)
        .unwrap_or(StepPlan::Running);

    if plan == StepPlan::Running {
        let was_stepping = WORKER_CTX.with(|cell| {
            let mut ctx = cell.borrow_mut();
            std::mem::replace(&mut ctx.owns_singlestep, false)
        });
        if was_stepping {
            ffi::lua_singlestep(state, 0);
        }
        return;
    }

    let depth = ffi::lua_stackdepth(state);
    let (_, cur_line) = query_top_location(state, ar);
    let line = cur_line as i32;
    if plan.should_halt(depth, line) {
        suspend_worker(state, ar);
    }
}

// =============================================================================
// Unit Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let guard = TEST_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        clear_all_breakpoints();
        reset_for_play();
        set_worker_thread(false);
        guard
    }

    #[test]
    fn normalize_source_strips_prefixes_and_whitespace() {
        assert_eq!(
            normalize_source("  =game.ServerScriptService.Main  "),
            "ServerScriptService.Main"
        );
        assert_eq!(
            normalize_source("@StarterGui.Hud.Client"),
            "StarterGui.Hud.Client"
        );
        assert_eq!(
            normalize_source("=@game.ReplicatedStorage.Util"),
            "ReplicatedStorage.Util"
        );
        assert_eq!(normalize_source("Workspace.Script"), "Workspace.Script");
        assert_eq!(normalize_source("   "), "");
    }

    #[test]
    fn source_matches_handles_exact_suffix_and_starter_clones() {
        assert!(source_matches(
            "ServerScriptService.Combat",
            "game.ServerScriptService.Combat"
        ));
        assert!(source_matches(
            "Players.Alice.PlayerScripts.Camera",
            "StarterPlayer.StarterPlayerScripts.Camera"
        ));
        assert!(source_matches(
            "Players.Bob.PlayerGui.Menu.LocalScript",
            "StarterGui.Menu.LocalScript"
        ));
        assert!(source_matches(
            "Players.Bob.Backpack.Sword.Swing",
            "StarterPack.Sword.Swing"
        ));
        assert!(source_matches(
            "Workspace.Bob.Animate",
            "StarterPlayer.StarterCharacterScripts.Animate"
        ));
        assert!(source_matches(
            "ServerScriptService.Folder.Init",
            "Folder.Init"
        ));
        assert!(!source_matches("", "ServerScriptService.Init"));
        assert!(!source_matches("ServerScriptService.Init", ""));
        assert!(!source_matches(
            "ServerScriptService.MyInit",
            "Init"
        ));
    }

    #[test]
    fn breakpoint_table_crud_and_versioning() {
        let _lock = test_guard();
        let v0 = bp_version();

        // Line 0 is rejected.
        assert!(!toggle_breakpoint("ServerScriptService.A", 0));
        assert!(!has_any_breakpoints());

        // Toggle on -> off -> on.
        assert!(toggle_breakpoint("=game.ServerScriptService.A", 12));
        assert!(has_any_breakpoints());
        assert!(bp_version() > v0);
        assert_eq!(
            breakpoints_for("ServerScriptService.A"),
            BTreeSet::from([12])
        );

        assert!(toggle_breakpoint("ServerScriptService.A", 5));
        assert!(toggle_breakpoint("ReplicatedStorage.B", 3));

        // Disable single breakpoint.
        assert!(set_breakpoint_enabled("ServerScriptService.A", 12, false));
        assert_eq!(
            breakpoints_for("ServerScriptService.A"),
            BTreeSet::from([5])
        );
        assert_eq!(
            breakpoints_with_state_for("ServerScriptService.A"),
            BTreeMap::from([(5, true), (12, false)])
        );

        // Sorted listing across sources and lines.
        let list = all_breakpoints();
        assert_eq!(
            list,
            vec![
                BreakpointEntry {
                    source: "ReplicatedStorage.B".into(),
                    line: 3,
                    enabled: true,
                },
                BreakpointEntry {
                    source: "ServerScriptService.A".into(),
                    line: 5,
                    enabled: true,
                },
                BreakpointEntry {
                    source: "ServerScriptService.A".into(),
                    line: 12,
                    enabled: false,
                },
            ]
        );

        // Disable all clears fast-path flag while preserving entries.
        set_all_breakpoints_enabled(false);
        assert!(!has_any_breakpoints());
        assert_eq!(all_breakpoints().len(), 3);

        // Re-enable all restores fast-path flag.
        set_all_breakpoints_enabled(true);
        assert!(has_any_breakpoints());

        // Remove individual breakpoint.
        assert!(remove_breakpoint("ReplicatedStorage.B", 3));
        assert!(!remove_breakpoint("ReplicatedStorage.B", 3));
        assert_eq!(all_breakpoints().len(), 2);

        clear_all_breakpoints();
        assert!(!has_any_breakpoints());
        assert!(all_breakpoints().is_empty());
    }

    #[test]
    fn step_plan_transitions_behave_accurately() {
        assert!(!StepPlan::Running.should_halt(1, 10));
        assert!(!StepPlan::Into.should_halt(1, 0));
        assert!(StepPlan::Into.should_halt(3, 7));

        let over = StepPlan::Over {
            frame_depth: 2,
            start_line: 10,
        };
        assert!(!over.should_halt(2, 10)); // Same line at same depth
        assert!(over.should_halt(2, 11)); // Next line at same depth
        assert!(!over.should_halt(3, 11)); // Deeper callee frame
        assert!(over.should_halt(1, 5)); // Returned to caller

        let out = StepPlan::Out { target_depth: 1 };
        assert!(!out.should_halt(2, 20));
        assert!(out.should_halt(1, 20));
        assert!(out.should_halt(0, 1));
        assert!(!out.should_halt(1, 0));
    }

    #[test]
    fn live_vm_breakpoint_pause_step_and_abort() {
        let _lock = test_guard();
        assert!(toggle_breakpoint("ServerScriptService.Demo", 3));

        let handle = std::thread::spawn(|| {
            set_worker_thread(true);
            reset_for_play();

            let lua = Lua::new();
            lua.enable_jit(false);
            lua.set_compiler(
                crate::bytecode_cache::compiler()
                    .set_optimization_level(0)
                    .set_debug_level(2),
            );
            let mut cb_ptr: usize = 0;
            unsafe {
                lua.exec_raw::<()>((), |state| {
                    cb_ptr = ffi::lua_callbacks(state) as usize;
                })
                .expect("read callbacks");
            }
            attach(&lua, cb_ptr as *mut ffi::lua_Callbacks);

            let src = "local x = 10\nlocal y = 20\nlocal z = x + y\nreturn z\n";
            let func = lua
                .load(src)
                .set_name("=ServerScriptService.Demo")
                .into_function()
                .expect("compile demo chunk");
            arm_function_breakpoints(&lua, &func, "ServerScriptService.Demo");

            let result: i64 = func.call(()).expect("run demo chunk");
            detach(cb_ptr);
            set_worker_thread(false);
            result
        });

        // Wait up to 2s for the worker to pause at line 3.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !is_paused() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(is_paused(), "worker did not hit breakpoint on line 3");

        let snap = pause_snapshot().expect("pause snapshot available");
        assert_eq!(snap.source, "ServerScriptService.Demo");
        assert_eq!(snap.line, 3);
        assert!(snap.locals.iter().any(|v| v.name == "x" && v.value == "10"));
        assert!(snap.locals.iter().any(|v| v.name == "y" && v.value == "20"));

        // Step over to line 4.
        resume(StepAction::StepOver);
        let step_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(next_snap) = pause_snapshot() {
                if next_snap.line == 4 {
                    assert!(next_snap
                        .locals
                        .iter()
                        .any(|v| v.name == "z" && v.value == "30"));
                    break;
                }
            }
            assert!(
                Instant::now() < step_deadline,
                "worker did not step over to line 4"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // Continue to completion.
        resume(StepAction::Continue);
        let ret = handle.join().expect("worker joined cleanly");
        assert_eq!(ret, 30);
        assert!(!is_paused());
    }

    #[test]
    fn abort_pause_unblocks_suspended_worker() {
        let _lock = test_guard();
        assert!(toggle_breakpoint("ServerScriptService.AbortDemo", 2));

        let handle = std::thread::spawn(|| {
            set_worker_thread(true);
            reset_for_play();

            let lua = Lua::new();
            lua.enable_jit(false);
            lua.set_compiler(
                crate::bytecode_cache::compiler()
                    .set_optimization_level(0)
                    .set_debug_level(2),
            );
            let mut cb_ptr: usize = 0;
            unsafe {
                lua.exec_raw::<()>((), |state| {
                    cb_ptr = ffi::lua_callbacks(state) as usize;
                })
                .expect("read callbacks");
            }
            attach(&lua, cb_ptr as *mut ffi::lua_Callbacks);

            let code = "local a = 1\nlocal b = a + 1\nreturn b\n";
            let func = lua
                .load(code)
                .set_name("=ServerScriptService.AbortDemo")
                .into_function()
                .expect("compile abort demo");
            arm_function_breakpoints(&lua, &func, "ServerScriptService.AbortDemo");

            let out: i64 = func.call(()).expect("run abort demo");
            detach(cb_ptr);
            set_worker_thread(false);
            out
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        while !is_paused() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(is_paused(), "worker did not pause before abort");

        abort_pause();
        let ret = handle.join().expect("worker exited cleanly after abort");
        assert_eq!(ret, 2);
        assert!(!is_paused());
        assert!(pause_snapshot().is_none());
    }
}
