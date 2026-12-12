//! Fingers on the editor. egui's own touch support is thin: the first finger
//! is the mouse pointer (with the left button down), so a finger laid on an
//! Explorer row starts a drag of that row instead of scrolling the list,
//! and a finger on the 3D view box-selects instead of turning the camera.
//! This layer sits in `App::raw_input_hook`, before egui reads the frame's
//! events, and turns the raw `Event::Touch` stream into what a touch UI
//! expects, dropping the pointer events egui-winit made up for the finger:
//!
//! * A finger that moves at once scrolls the panel under it (wheel events,
//!   which every `ScrollArea` takes) and keeps going for a moment after the
//!   lift (a fling).
//! * A finger that stays put for [`HOLD`] and then moves is a normal
//!   press and drag (Explorer rows, text selection, sliders, panel
//!   splitters, windows), as press-and-hold does in every mobile UI.
//! * A finger lifted without moving is a tap (a click).
//! * A finger still for [`LONG_PRESS`] is a right click where it landed:
//!   the context menus (Explorer rows, dock tabs, the text fields' Cut /
//!   Copy / Paste menu, src/text_menu.rs). No left press goes out before
//!   it, so a selection under the finger is kept for the menu.
//! * On the 3D view a finger that moves at once is a right-button drag:
//!   the editor camera's look, the game's camera in Play. A finger on a
//!   transform handle drags it at once. A second finger makes a pinch
//!   (zoom) or a two-finger pan, read by the viewport from
//!   `InputState::multi_touch`.
//! * In Play, a finger landing bottom-left is the movement stick and
//!   bottom-right the jump button: they hold the W / A / S / D and Space
//!   keys down, which the character and UserInputService already follow.
//!   That is the fallback for a game run without touch identity
//!   (`ROSTUDIO_TOUCH=0`). With it ([`Zones::game`], the default on
//!   Android), the fingers that land on the game view are the game's:
//!   they go out as they came through [`Touch::take_game_events`] — one
//!   `UserInputType.Touch` InputObject each, for the game's GUIs, its
//!   scripts, and Roblox's own thumbstick and jump button (the
//!   PlayerModule draws those once `UserInputService.TouchEnabled` is
//!   true: src/play_game.rs, "Fingers in Play") — and egui never sees
//!   them: no pointer, no scroll, no pinch of the editor's.
//!
//! A finger's lift leaves the pointer where it was for the rest of that
//! frame: the `PointerGone` goes to egui at the start of the next one.
//! egui's `latest_pos` (what `Response::hover_pos` reads) is cleared by a
//! `PointerGone` in the frame it comes, and the editor's GUI input
//! (src/gui_input.rs, the game's and the plugin widgets' GuiButtons)
//! takes a press or release only where the pointer hovers — a tap whose
//! press, release and `PointerGone` came in one frame was no click there.
//!
//! The viewport tells this layer where things are each frame ([`Zones`]);
//! the rest is [`Touch::filter`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use rostudio_core::mech;
use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchId, TouchPhase, Vec2};

// Tuning values: src/mech.rs (touch screens), docs/MECHANICS.md.
/// Still for this long: the finger is a press (then a drag), not a scroll.
pub const HOLD: Duration = Duration::from_millis(mech::TOUCH_HOLD_MS);
/// Moved this far (points) before [`HOLD`]: a scroll (or a look).
pub const SLOP: f32 = mech::TOUCH_SLOP_POINTS;
/// Finger jitter tolerance (points) for UI chrome buttons before a tap turns into a scroll.
/// Matches `max_click_dist = 12.0` configured for Android in `src/android/mod.rs`.
pub const UI_TAP_SLOP: f32 = 12.0;
/// Extra jitter tolerance (points) while a dropdown / popup menu is open so tapping
/// menu items never accidentally degrades into a scroll or dismisses the menu.
pub const POPUP_TAP_SLOP: f32 = 16.0;
/// Expire orphaned UI/viewport touches that receive no events for this long (e.g. missed
/// Android `ACTION_UP`/`ACTION_CANCEL` after edge gestures or system bar swipes).
pub const STALE_TOUCH_TIMEOUT: Duration = Duration::from_secs(5);
/// If a new UI tap arrives while another finger holds `self.pointer` with no activity
/// for this long, treat the old pointer as orphaned and hand off immediately.
pub const STALE_POINTER_ON_NEW_START: Duration = Duration::from_millis(1500);
/// Expire orphaned `foreign` touches after switching from Start Page to Editor.
const STALE_FOREIGN_TIMEOUT: Duration = Duration::from_secs(2);
/// On `TouchPhase::Cancel`, prune any other UI/viewport touches idle longer than this.
const CANCEL_ORPHAN_AGE: Duration = Duration::from_millis(500);
/// Maximum frames to defer viewport `Pending -> Look` so async `plugin_tick`
/// can update `Zones::handle_hover` on gizmo touch-down.
const HANDLE_HOVER_DEFER_FRAMES: u64 = 3;
/// Wall-clock cap for gizmo `handle_hover` deferral beyond the mandatory 1-frame pass
/// so low-FPS devices never feel sluggish when starting a camera orbit.
const HANDLE_HOVER_DEFER_MAX: Duration = Duration::from_millis(60);
/// Movement distance (points) before `HOLD` that distinguishes a slow UI panel scroll
/// from a motionless hold-then-drag.
const UI_SLOW_SCROLL_DETECT: f32 = 4.0;
/// Maximum finger wobble (points) allowed during a steady hold on a `hold_drag`
/// item (Toolbox card or movable Explorer row) before it is treated as a scroll.
const HOLD_DRAG_TOLERANCE: f32 = 10.0;
/// Still for this long on the chrome: a right click (a context menu).
pub const LONG_PRESS: Duration = Duration::from_millis(mech::TOUCH_LONG_PRESS_MS);
/// A fling slower than this (points / s) stops.
const FLING_STOP: f32 = mech::TOUCH_FLING_STOP_POINTS_PER_S;
/// Fling speed decays by e^-FLING_DECAY per second.
const FLING_DECAY: f32 = mech::TOUCH_FLING_DECAY_PER_S;
/// The lift's speed is averaged over the finger's last samples this old.
const FLING_WINDOW: Duration = Duration::from_millis(mech::TOUCH_FLING_WINDOW_MS);
/// The stick's knob moves this far (points) from where the finger landed.
pub const STICK_RADIUS: f32 = mech::TOUCH_STICK_RADIUS_POINTS;
/// The stick does nothing inside this radius.
const STICK_DEAD: f32 = mech::TOUCH_STICK_DEAD_POINTS;
/// The jump button's side (points) and its distance from the view's corner.
const JUMP_SIZE: f32 = mech::TOUCH_JUMP_SIZE_POINTS;
const JUMP_MARGIN: f32 = mech::TOUCH_JUMP_MARGIN_POINTS;

/// Where the movement stick and the jump button are on a view of `rect`
/// while the game has the input: the stick anywhere in the bottom-left
/// part (Roblox's dynamic thumbstick appears under the finger there), the
/// jump button a square in the bottom-right corner.
pub fn play_zones(rect: Rect) -> (Option<Rect>, Option<Rect>) {
    if !rect.is_positive() || rect.width() < 200.0 || rect.height() < 120.0 {
        return (None, None);
    }
    let stick = Rect::from_min_max(
        Pos2::new(rect.min.x, rect.min.y + rect.height() * 0.5),
        Pos2::new(rect.min.x + rect.width() * 0.35, rect.max.y),
    );
    let jump = Rect::from_min_size(
        Pos2::new(rect.max.x - JUMP_MARGIN - JUMP_SIZE, rect.max.y - JUMP_MARGIN - JUMP_SIZE),
        Vec2::splat(JUMP_SIZE),
    );
    (Some(stick), Some(jump))
}

/// What the viewport laid out last frame.
#[derive(Clone, Debug)]
pub struct Zones {
    /// The 3D view's panel (`Rect::NOTHING` when it isn't on screen).
    pub viewport: Rect,
    /// Play, with the game taking the input (the stick and jump show).
    pub playing: bool,
    /// The game takes the fingers that land on the view (the module doc):
    /// reported through [`Touch::take_game_events`]; no stick, no jump
    /// button of this layer's.
    pub game: bool,
    /// The editor's own widgets over the game view (the hotbar's slots,
    /// the chat box): fingers landing there stay egui's with `game` on.
    pub ui: Vec<Rect>,
    /// Regions (such as floating window title bars and resize grips) where a
    /// touch drag immediately starts a Primary pointer drag instead of scrolling.
    pub direct_drag: Vec<Rect>,
    /// CoreGui ScrollingFrame rects inside the edit viewport where a touch drag
    /// should scroll the plugin list instead of orbiting the 3D camera.
    pub core_scroll: Vec<Rect>,
    /// Where a finger starts the movement stick / presses jump.
    pub stick: Option<Rect>,
    pub jump: Option<Rect>,
    /// A transform handle is under the pointer (a press goes to it at once).
    pub handle_hover: bool,
    /// Edit-mode virtual joystick rect (drawn above ScreenGui; always wins over `direct_drag` and viewport touches).
    pub joystick: Option<Rect>,
    /// TouchId currently owned by the Edit-mode virtual joystick, if any.
    pub joystick_touch: Option<TouchId>,
    /// An activated plugin requested exclusive mouse (1-finger drags emit Primary instead of Look).
    pub plugin_exclusive_mouse: bool,
    /// On-screen virtual mouse touchpad rect (intercepted before Touch::filter).
    pub virtual_mouse_pad: Option<Rect>,
    /// Edge-docked restore pill when the virtual mouse touchpad is collapsed.
    pub virtual_mouse_pill: Option<Rect>,
    /// `Editor::frame_no` when these were written; older zones are stale.
    pub frame: u64,
}

impl Default for Zones {
    fn default() -> Self {
        Self { viewport: Rect::NOTHING, playing: false, game: false, ui: Vec::new(), direct_drag: Vec::new(), core_scroll: Vec::new(), stick: None, jump: None, handle_hover: false, joystick: None, joystick_touch: None, plugin_exclusive_mouse: false, virtual_mouse_pad: None, virtual_mouse_pill: None, frame: 0 }
    }
}

/// Frame-tagged screen rects of UI items that support touch hold-then-drag
/// (e.g. Toolbox item cards and movable Explorer tree rows). Stored in egui
/// context temp data so stale rects expire automatically without changing `Zones`.
#[derive(Clone, Default)]
struct HoldDragZones {
    frame: u64,
    rects: Vec<Rect>,
}

/// One-shot trigger emitted by [`Touch::filter`] when a steady touch hold on a
/// registered `hold_drag` rect satisfies [`HOLD`] and enters [`Mode::Press`].
#[derive(Clone, Copy)]
struct HoldDragTrigger {
    frame: u64,
    pos: Pos2,
}

fn hold_drag_zones_id() -> egui::Id {
    egui::Id::new("rostudio_touch_hold_drag_zones")
}

fn hold_drag_trigger_id() -> egui::Id {
    egui::Id::new("rostudio_touch_hold_drag_trigger")
}

/// Registers a screen-space rect that supports touch hold-then-drag (Toolbox cards,
/// movable Explorer rows). Normal swipes still scroll smoothly via `MouseWheel`;
/// holding steady for [`HOLD`] within `HOLD_DRAG_TOLERANCE` enters `Mode::Press`
/// and signals [`take_hold_drag_triggered`].
pub fn register_hold_drag_rect(ctx: &egui::Context, rect: Rect) {
    if !rect.is_positive() {
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        let zones = d.get_temp_mut_or_default::<HoldDragZones>(hold_drag_zones_id());
        if zones.frame != frame {
            zones.frame = frame;
            zones.rects.clear();
        }
        zones.rects.push(rect);
    });
}

fn is_in_hold_drag(ctx: &egui::Context, pos: Pos2) -> bool {
    let cur = ctx.cumulative_frame_nr();
    ctx.data(|d| {
        d.get_temp::<HoldDragZones>(hold_drag_zones_id())
            .is_some_and(|z| cur.saturating_sub(z.frame) <= 1 && z.rects.iter().any(|r| r.contains(pos)))
    })
}

fn mark_hold_drag_triggered(ctx: &egui::Context, pos: Pos2) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| {
        d.insert_temp(hold_drag_trigger_id(), HoldDragTrigger { frame, pos });
    });
}

/// Consumes and returns the touch-down position if [`Touch::filter`] just promoted
/// a steady hold inside a registered `hold_drag` rect into `Mode::Press` and
/// `predicate(pos)` matches the caller's widget rect.
pub fn take_hold_drag_triggered(
    ctx: &egui::Context,
    predicate: impl FnOnce(Pos2) -> bool,
) -> Option<Pos2> {
    let cur = ctx.cumulative_frame_nr();
    let pos = ctx.data(|d| {
        d.get_temp::<HoldDragTrigger>(hold_drag_trigger_id())
            .filter(|t| cur.saturating_sub(t.frame) <= 1)
            .map(|t| t.pos)
    })?;
    if predicate(pos) {
        ctx.data_mut(|d| {
            d.remove::<HoldDragTrigger>(hold_drag_trigger_id());
        });
        Some(pos)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Landed; tap, hold or move decide what it is.
    Pending,
    /// Scrolling the chrome.
    Scroll,
    /// A right-button drag on the 3D view (camera).
    Look,
    /// A delivered press (drag until the lift).
    Press,
    /// Two or more fingers on the 3D view: pinch / pan, no pointer.
    Multi,
    /// Delivered a long press (its menu is open): nothing until the lift.
    Done,
}

/// Per-touch-ID ownership decided once at `TouchPhase::Start` and locked for
/// the finger's entire lifetime (`Move`, `End`, `Cancel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchOwner {
    /// Started on any egui chrome, menu, ribbon, panel, popup, floating window,
    /// or `Zones::ui` overlay. Locked to UI for its entire lifetime — never
    /// triggers 3D viewport camera look/zoom/pan, 3D tap/click, or Playtest
    /// game/jump/stick input.
    Ui,
    /// Started on the Playtest 3D view with touch identity (`Zones::game`):
    /// routed exclusively through `take_game_events()` to Roblox's GUI & UIS.
    Game,
    /// Started on the fallback Playtest movement stick (`!Zones::game`).
    PlayStick,
    /// Started on the fallback Playtest jump button (`!Zones::game`).
    PlayJump,
    /// Started on the Edit-mode virtual joystick overlay (`Zones::ui`).
    EditorJoystick,
    /// Started on the unobstructed 3D viewport (camera look, part drag, tap,
    /// or pinch/pan).
    Viewport,
}

struct Pointer {
    id: TouchId,
    start: Pos2,
    pos: Pos2,
    /// Last finger position for which a `MouseWheel` scroll delta was emitted.
    /// Updated on every emitted wheel event so cumulative scroll matches 1:1
    /// with finger travel in logical pixels.
    last_scroll_pos: Pos2,
    /// True if the finger moved noticeably before `HOLD` elapsed, distinguishing
    /// a slow UI scroll from a motionless hold-then-drag.
    moved_before_hold: bool,
    since: Instant,
    start_frame: u64,
    in_view: bool,
    mode: Mode,
    /// Recent positions for the fling speed.
    samples: VecDeque<(Instant, Pos2)>,
}

struct Fling {
    pos: Pos2,
    vel: Vec2,
    last: Instant,
}

/// A finger the game has ([`Zones::game`]), as it came from the screen
/// (window coordinates, points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GameTouch {
    pub id: TouchId,
    pub phase: TouchPhase,
    pub pos: Pos2,
}

/// Game touches kept between two reads at most (frames that drew no
/// viewport): more than this means nobody is reading them.
const GAME_EVENTS_MAX: usize = 512;

/// The movement stick while a finger holds it.
#[derive(Clone, Copy, Debug)]
pub struct Stick {
    pub id: TouchId,
    /// Where the finger landed (the base).
    pub center: Pos2,
    /// Where it is now.
    pub pos: Pos2,
    since: Instant,
    /// Left the dead zone at some point (a quick lift before that is a
    /// tap on whatever GUI is there, not a stick).
    moved: bool,
}

impl Stick {
    /// The knob's position, within [`STICK_RADIUS`] of the base.
    pub fn knob(&self) -> Pos2 {
        let d = self.pos - self.center;
        let len = d.length();
        if len <= STICK_RADIUS {
            self.pos
        } else {
            self.center + d * (STICK_RADIUS / len)
        }
    }

    /// The movement keys this deflection holds.
    fn keys(&self) -> BTreeSet<Key> {
        let d = self.pos - self.center;
        let len = d.length();
        let mut k = BTreeSet::new();
        if len < STICK_DEAD {
            return k;
        }
        // Eight directions: a component counts past ~22° off the other axis.
        let t = len * 0.38;
        if -d.y > t {
            k.insert(Key::W);
        }
        if d.y > t {
            k.insert(Key::S);
        }
        if d.x > t {
            k.insert(Key::D);
        }
        if -d.x > t {
            k.insert(Key::A);
        }
        k
    }
}

pub struct Touch {
    pub zones: Zones,
    /// Fingers on the screen now.
    active: BTreeSet<TouchId>,
    pointer: Option<Pointer>,
    fling: Option<Fling>,
    pub stick: Option<Stick>,
    jump: Option<TouchId>,
    /// Keys the stick / jump hold down.
    held: BTreeSet<Key>,
    /// Frames since the last touch: a mouse's own events pass when fingers
    /// have been away for a while.
    pub last_touch: Option<Instant>,
    /// Switched off ([`Touch::set_enabled`]): events pass as they come.
    off: bool,
    /// When true, single-finger camera orbit (`Mode::Look`) on the 3D view is
    /// locked off. Persists across frames, focus loss, and gesture restarts.
    rotation_locked: bool,
    /// A `PointerGone` owed to egui at the next frame (the module comment).
    gone: bool,
    /// A `MouseWheel` `TouchPhase::End` owed to egui at the next frame so a
    /// `TouchPhase::Move` delta in the current frame is not zeroed before
    /// `ScrollArea` reads it.
    pending_wheel_end: bool,
    /// Fingers that landed while switched off (or were down when it was
    /// switched off): egui's, with the pointer events winit makes for
    /// them, until they lift.
    foreign: BTreeSet<TouchId>,
    /// Fingers the game has ([`Zones::game`]), and their events since
    /// the viewport last read them.
    game_fingers: BTreeSet<TouchId>,
    game_events: Vec<GameTouch>,
    /// Edit-mode fingers that started inside `Zones::ui` (e.g. virtual joystick):
    /// raw Touch events pass through without creating a viewport Mode::Look camera drag.
    ui_fingers: BTreeSet<TouchId>,
    /// Per-touch-ID ownership locked at `TouchPhase::Start` until `End`/`Cancel`.
    owners: BTreeMap<TouchId, TouchOwner>,
    /// Set once 2+ viewport fingers are down; suppresses starting a new 1-finger
    /// pointer (e.g. PluginMouse Button1Down) until all viewport fingers lift back to 0.
    viewport_multi_lock: bool,
    /// Last activity timestamp per active `TouchId`, used to prune orphaned touches
    /// whose `End`/`Cancel` was lost by Android gesture navigation or popup dismissal.
    last_seen: BTreeMap<TouchId, Instant>,
    /// Last activity timestamp per `foreign` `TouchId` so a missed lift during
    /// Start-Page -> Editor transition never permanently disables `Touch::filter`.
    foreign_last_seen: BTreeMap<TouchId, Instant>,
}

impl Default for Touch {
    fn default() -> Self {
        #[cfg(not(test))]
        let rotation_locked = touch_rotation_lock();
        #[cfg(test)]
        let rotation_locked = false;
        Self {
            zones: Zones::default(),
            active: BTreeSet::new(),
            pointer: None,
            fling: None,
            stick: None,
            jump: None,
            held: BTreeSet::new(),
            last_touch: None,
            off: false,
            rotation_locked,
            gone: false,
            pending_wheel_end: false,
            foreign: BTreeSet::new(),
            game_fingers: BTreeSet::new(),
            game_events: Vec::new(),
            ui_fingers: BTreeSet::new(),
            owners: BTreeMap::new(),
            viewport_multi_lock: false,
            last_seen: BTreeMap::new(),
            foreign_last_seen: BTreeMap::new(),
        }
    }
}

fn key_event(key: Key, pressed: bool) -> Event {
    Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: Modifiers::NONE }
}

fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
}

fn wheel(delta: Vec2, phase: TouchPhase) -> Event {
    Event::MouseWheel { unit: MouseWheelUnit::Point, delta, phase, modifiers: Modifiers::NONE }
}

impl Touch {
    /// Whether the zones describe the frame that just ended.
    fn zones_fresh(&self, frame_no: u64) -> bool {
        self.zones.frame == frame_no
    }

    /// Number of currently active touches locked to the 3D viewport.
    fn active_viewport_touches(&self) -> usize {
        self.owners.values().filter(|o| **o == TouchOwner::Viewport).count()
    }

    /// Whether any modal dialog, color picker, sequence editor, or popup is open.
    fn modal_active(ctx: &egui::Context) -> bool {
        is_modal_open()
            || egui::Popup::is_any_open(ctx)
            || ctx.data(|d| d.get_temp::<bool>(egui::Id::new("rostudio_modal_open")).unwrap_or(false))
    }

    /// Whether `pos` is on the unobstructed 3D view itself (not a window,
    /// popup, modal, menu, ribbon, virtual joystick, or `Zones::ui` / `Zones::direct_drag` overlay).
    fn on_view(&self, ctx: &egui::Context, pos: Pos2, frame_no: u64) -> bool {
        self.zones_fresh(frame_no)
            && !Self::modal_active(ctx)
            && self.zones.viewport.contains(pos)
            && !self.zones.joystick.is_some_and(|r| r.contains(pos))
            && !self.zones.virtual_mouse_pad.is_some_and(|r| r.contains(pos))
            && !self.zones.virtual_mouse_pill.is_some_and(|r| r.contains(pos))
            && !self.zones.ui.iter().any(|r| r.contains(pos))
            && !self.zones.direct_drag.iter().any(|r| r.contains(pos))
            && ctx.layer_id_at(pos).is_none_or(|l| l.order == egui::Order::Background)
    }

    /// Rewrites the frame's raw input (see the module doc). `frame_no` is
    /// the editor's frame counter, to tell fresh zones from stale ones.
    pub fn filter(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, frame_no: u64) {
        let now = Instant::now();
        // Prune orphaned foreign touches when the layer is enabled so a missed lift
        // during Start Page -> Editor transition, touch cancellation, or panel switch
        // never permanently bypasses `filter` and freezes `DragScroll::Never` panels.
        if !self.off && !self.foreign.is_empty() {
            self.foreign.retain(|id| {
                self.foreign_last_seen
                    .get(id)
                    .is_some_and(|t| now.saturating_duration_since(*t) < STALE_FOREIGN_TIMEOUT)
            });
            let has_start = raw
                .events
                .iter()
                .any(|ev| matches!(ev, Event::Touch { phase: TouchPhase::Start, .. }));
            if has_start && self.active.is_empty() {
                // Keep only foreign IDs that are actively moving in this exact batch;
                // any silent foreign ID when a fresh touch begins is orphaned.
                let moving_foreign: BTreeSet<TouchId> = raw
                    .events
                    .iter()
                    .filter_map(|ev| match ev {
                        Event::Touch { id, phase: TouchPhase::Move, .. }
                            if self.foreign.contains(id) =>
                        {
                            Some(*id)
                        }
                        _ => None,
                    })
                    .collect();
                self.foreign.retain(|id| moving_foreign.contains(id));
            }
            // If the OS reused a TouchId for a new Start, it is no longer foreign.
            for ev in &raw.events {
                if let Event::Touch { id, phase: TouchPhase::Start, .. } = ev {
                    self.foreign.remove(id);
                }
            }
            self.foreign_last_seen.retain(|id, _| self.foreign.contains(id));
        }
        // Switched off, or fingers from then still down: egui gets the
        // events as winit made them (its own touch rules: drag-to-scroll,
        // long press menus), until every such finger has lifted.
        if self.off || !self.foreign.is_empty() {
            if std::mem::take(&mut self.gone)
                && self.pointer.as_ref().is_none_or(|p| p.mode == Mode::Multi)
            {
                raw.events.insert(0, Event::PointerGone);
            }
            if std::mem::take(&mut self.pending_wheel_end) {
                raw.events.insert(0, wheel(Vec2::ZERO, TouchPhase::End));
            }
            for ev in &raw.events {
                match ev {
                    Event::Touch { id, phase: TouchPhase::Start, .. } => {
                        self.last_touch = Some(now);
                        if self.off {
                            // Prune stale foreign IDs when a fresh touch begins while off.
                            self.foreign.retain(|fid| {
                                self.foreign_last_seen
                                    .get(fid)
                                    .is_some_and(|t| now.saturating_duration_since(*t) < STALE_FOREIGN_TIMEOUT)
                            });
                            self.foreign.insert(*id);
                            self.foreign_last_seen.insert(*id, now);
                            self.foreign_last_seen.retain(|fid, _| self.foreign.contains(fid));
                        }
                    }
                    Event::Touch { id, phase: TouchPhase::Move, .. } => {
                        self.last_touch = Some(now);
                        if self.foreign.contains(id) {
                            self.foreign_last_seen.insert(*id, now);
                        }
                    }
                    Event::Touch { id, phase: TouchPhase::End | TouchPhase::Cancel, .. } => {
                        self.last_touch = Some(now);
                        self.foreign.remove(id);
                        self.foreign_last_seen.remove(id);
                        if matches!(ev, Event::Touch { phase: TouchPhase::Cancel, .. }) {
                            self.foreign.retain(|fid| {
                                self.foreign_last_seen
                                    .get(fid)
                                    .is_some_and(|t| now.saturating_duration_since(*t) < CANCEL_ORPHAN_AGE)
                            });
                            self.foreign_last_seen.retain(|fid, _| self.foreign.contains(fid));
                        }
                    }
                    Event::WindowFocused(false) => {
                        self.foreign.clear();
                        self.foreign_last_seen.clear();
                    }
                    _ => {}
                }
            }
            return;
        }
        let mut out: Vec<Event> = Vec::with_capacity(raw.events.len() + 8);
        // The pointer of a finger lifted (or cancelled into Multi) last frame
        // leaves now, ahead of this frame's events. Push directly into `out` so
        // `synthetic = !self.active.is_empty()` cannot swallow it.
        if std::mem::take(&mut self.pending_wheel_end) {
            out.push(wheel(Vec2::ZERO, TouchPhase::End));
        }
        if std::mem::take(&mut self.gone)
            && self.pointer.as_ref().is_none_or(|p| p.mode == Mode::Multi)
        {
            out.push(Event::PointerGone);
        }
        // Pointer events in a batch with touch events (or while a finger is
        // down) are egui-winit's stand-ins for the finger: ours replace them.
        let mut synthetic = !self.active.is_empty();
        for ev in raw.events.drain(..) {
            match ev {
                Event::WindowFocused(false) => {
                    // No lifts come for fingers down when the activity
                    // pauses: everything lets go.
                    self.let_go(&mut out);
                    self.active.clear();
                    self.last_seen.clear();
                    self.foreign.clear();
                    self.foreign_last_seen.clear();
                    out.push(ev);
                }
                Event::Touch { id, phase, pos, .. } => {
                    synthetic = true;
                    if captured_hardware_mouse() {
                        set_captured_hardware_mouse(false);
                    }
                    set_kbm_active(false);
                    self.last_touch = Some(now);
                    let control = self.on_touch(ctx, id, phase, pos, now, frame_no, &mut out);
                    // egui keeps seeing Viewport / EditorJoystick fingers for
                    // multi-touch gestures and joystick tracking, but never
                    // Game, PlayStick, PlayJump, or Ui fingers (so a UI finger
                    // scrolling a ribbon/panel can never combine into a viewport
                    // pinch/pan or leak into editor_joystick).
                    if !control {
                        out.push(ev);
                    }
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone if synthetic => {}
                other => {
                    if !synthetic {
                        let recent_touch = self
                            .last_touch
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(800));
                        match &other {
                            Event::PointerMoved(_)
                            | Event::PointerButton { .. }
                            | Event::MouseWheel { .. }
                            | Event::MouseMoved(_) => {
                                if cfg!(target_os = "android") && !recent_touch && has_hardware_mouse() {
                                    set_kbm_active(true);
                                }
                            }
                            Event::Key { physical_key: Some(k), .. }
                                if *k != Key::Escape
                                    && cfg!(target_os = "android")
                                    && !recent_touch
                                    && has_hardware_keyboard() =>
                            {
                                set_kbm_active(true);
                            }
                            _ => {}
                        }
                    }
                    out.push(other);
                }
            }
        }
        self.tick(ctx, now, frame_no, &mut out);
        if self.gone || self.pending_wheel_end {
            ctx.request_repaint();
        }
        raw.events = out;
    }

    /// One finger event. True when the finger is (or was, for a lift) the
    /// stick or the jump button.
    fn on_touch(
        &mut self,
        ctx: &egui::Context,
        id: TouchId,
        phase: TouchPhase,
        pos: Pos2,
        now: Instant,
        frame_no: u64,
        out: &mut Vec<Event>,
    ) -> bool {
        match phase {
            TouchPhase::Start => {
                // If the OS reused a TouchId without sending End/Cancel first,
                // cleanly release any stale ownership for that id.
                if let Some(prev_owner) = self.owners.remove(&id) {
                    match prev_owner {
                        TouchOwner::Game => {
                            if self.game_fingers.remove(&id) {
                                self.push_game(GameTouch { id, phase: TouchPhase::Cancel, pos });
                            }
                        }
                        TouchOwner::PlayStick => {
                            if self.stick.is_some_and(|s| s.id == id) {
                                self.stick = None;
                                self.sync_stick_keys(out);
                            }
                        }
                        TouchOwner::PlayJump => {
                            if self.jump == Some(id) {
                                self.jump = None;
                                self.set_held(Key::Space, false, out);
                            }
                        }
                        TouchOwner::EditorJoystick => {
                            self.ui_fingers.remove(&id);
                        }
                        TouchOwner::Ui | TouchOwner::Viewport => {
                            if self.pointer.as_ref().is_some_and(|p| p.id == id) {
                                if let Some(p) = self.pointer.take() {
                                    match p.mode {
                                        Mode::Look => out.push(button(p.pos, PointerButton::Secondary, false)),
                                        Mode::Press => out.push(button(p.pos, PointerButton::Primary, false)),
                                        Mode::Scroll => out.push(wheel(Vec2::ZERO, TouchPhase::End)),
                                        Mode::Pending | Mode::Multi | Mode::Done => {}
                                    }
                                }
                            }
                            if self.active_viewport_touches() == 0 {
                                self.viewport_multi_lock = false;
                            }
                        }
                    }
                }
                self.active.insert(id);
                self.last_seen.insert(id, now);
                if self.fling.take().is_some() {
                    out.push(wheel(Vec2::ZERO, TouchPhase::End));
                    out.push(Event::PointerGone);
                }
                let fresh = self.zones_fresh(frame_no);
                let in_view = self.on_view(ctx, pos, frame_no);
                if fresh && self.zones.playing && self.zones.game && in_view {
                    // The game's finger: out through take_game_events,
                    // never egui's.
                    self.owners.insert(id, TouchOwner::Game);
                    self.game_fingers.insert(id);
                    self.push_game(GameTouch { id, phase, pos });
                    return true;
                }
                let on_joystick = fresh
                    && !self.zones.playing
                    && (self.zones.joystick.is_some_and(|r| r.contains(pos))
                        || self.zones.joystick_touch == Some(id));
                if on_joystick
                    && !Self::modal_active(ctx)
                    && ctx.layer_id_at(pos).is_none_or(|l| l.order == egui::Order::Background)
                {
                    // Finger landed on the Edit-mode virtual joystick (drawn above ScreenGui):
                    // keep raw Event::Touch strictly for the joystick and never capture
                    // arbitrary `self.zones.ui` rects here (those are already excluded from
                    // `on_view` so normal `TouchOwner::Ui` synthesizes PointerButton clicks).
                    self.owners.insert(id, TouchOwner::EditorJoystick);
                    self.ui_fingers.insert(id);
                    return false;
                }
                if fresh && self.zones.playing && !self.zones.game && in_view {
                    if self.stick.is_none() && self.zones.stick.is_some_and(|z| z.contains(pos)) {
                        self.owners.insert(id, TouchOwner::PlayStick);
                        self.stick = Some(Stick { id, center: pos, pos, since: now, moved: false });
                        return true;
                    }
                    if self.jump.is_none() && self.zones.jump.is_some_and(|z| z.contains(pos)) {
                        self.owners.insert(id, TouchOwner::PlayJump);
                        self.jump = Some(id);
                        self.set_held(Key::Space, true, out);
                        return true;
                    }
                }
                let owner = if in_view { TouchOwner::Viewport } else { TouchOwner::Ui };
                self.owners.insert(id, owner);
                let viewport_count = self.active_viewport_touches();
                if in_view && (self.viewport_multi_lock || viewport_count >= 2) {
                    // Two or more fingers on the 3D viewport (or a finger landing while a
                    // previous 2-finger gesture still has another viewport finger held down):
                    // immediately release any active 1-finger look/press (e.g. PluginMouse
                    // Button1Down) and stay in Multi until ALL viewport fingers lift to 0.
                    self.viewport_multi_lock = true;
                    if let Some(p) = self.pointer.as_mut() {
                        if p.in_view && p.mode != Mode::Multi {
                            match p.mode {
                                Mode::Look => out.push(button(p.pos, PointerButton::Secondary, false)),
                                Mode::Press => out.push(button(p.pos, PointerButton::Primary, false)),
                                _ => {}
                            }
                            p.mode = Mode::Multi;
                            self.gone = true;
                        }
                    }
                } else {
                    // If a new UI touch arrives while `self.pointer` is held by a different
                    // finger that already finished a long-press (`Mode::Done`) or has gone
                    // silent (missed `End`/`Cancel`), cleanly release the stale pointer so
                    // buttons and dropdown menus always respond on the first tap.
                    if !in_view {
                        let reclaim_id = self.pointer.as_ref().and_then(|p| {
                            if p.id == id {
                                return None;
                            }
                            let stale = self
                                .last_seen
                                .get(&p.id)
                                .is_none_or(|t| now.saturating_duration_since(*t) >= STALE_POINTER_ON_NEW_START);
                            if p.mode == Mode::Done || stale {
                                Some((p.id, stale))
                            } else {
                                None
                            }
                        });
                        if let Some((old_id, stale)) = reclaim_id {
                            self.release_pointer_and_optionally_orphan(old_id, stale, out);
                        }
                    }
                    if self.pointer.is_none() {
                    // (a lift in this same frame owes no PointerGone: the
                    // pointer is this finger now)
                    self.gone = false;
                    let is_direct = !in_view && fresh && self.zones.direct_drag.iter().any(|r| r.contains(pos));
                    self.pointer = Some(Pointer {
                        id,
                        start: pos,
                        pos,
                        last_scroll_pos: pos,
                        moved_before_hold: false,
                        since: now,
                        start_frame: frame_no,
                        in_view,
                        mode: if is_direct { Mode::Press } else { Mode::Pending },
                        samples: VecDeque::from([(now, pos)]),
                    });
                    // Hover follows at once; for direct_drag controls (dock splitters,
                    // floating window handles, sliders) press immediately at touch-down
                    // so egui hit-tests at the exact landing point with zero SLOP jump.
                    out.push(Event::PointerMoved(pos));
                    if is_direct {
                        out.push(button(pos, PointerButton::Primary, true));
                    }
                } else if let Some(p) = self.pointer.as_mut() {
                    // A second finger on the 3D view (only if BOTH fingers are
                    // on the unobstructed viewport): a pinch or a pan from here
                    // on; whatever the first finger was doing ends.
                    if in_view && p.in_view && p.mode != Mode::Multi {
                        match p.mode {
                            Mode::Look => out.push(button(p.pos, PointerButton::Secondary, false)),
                            Mode::Press => out.push(button(p.pos, PointerButton::Primary, false)),
                            _ => {}
                        }
                        p.mode = Mode::Multi;
                        self.gone = true;
                        self.viewport_multi_lock = true;
                    }
                }
                }
                return owner == TouchOwner::Ui;
            }
            TouchPhase::Move => {
                if self.active.contains(&id) {
                    self.last_seen.insert(id, now);
                }
                let owner = self.owners.get(&id).copied();
                if self.ui_fingers.contains(&id) || self.zones.joystick_touch == Some(id) {
                    return false;
                }
                if self.game_fingers.contains(&id) {
                    self.push_game(GameTouch { id, phase, pos });
                    return true;
                }
                if self.stick.is_some_and(|s| s.id == id) {
                    if let Some(s) = self.stick.as_mut() {
                        s.pos = pos;
                        s.moved |= (pos - s.center).length() >= STICK_DEAD;
                    }
                    self.sync_stick_keys(out);
                    return true;
                }
                if self.jump == Some(id) {
                    return true;
                }
                let fresh_zones = self.zones_fresh(frame_no);
                let Some(p) = self.pointer.as_mut() else {
                    return owner == Some(TouchOwner::Ui);
                };
                if p.id != id {
                    return owner == Some(TouchOwner::Ui);
                }
                p.pos = pos;
                p.samples.push_back((now, pos));
                while p.samples.len() > 12 {
                    p.samples.pop_front();
                }
                match p.mode {
                    Mode::Pending => {
                        let dist = (pos - p.start).length();
                        let elapsed = now.duration_since(p.since);
                        let slow_scroll_thresh = if !p.in_view && is_in_hold_drag(ctx, p.start) {
                            HOLD_DRAG_TOLERANCE
                        } else {
                            UI_SLOW_SCROLL_DETECT
                        };
                        if !p.in_view && elapsed < HOLD && dist >= slow_scroll_thresh {
                            p.moved_before_hold = true;
                        }
                        // Immediately lock into gizmo drag once `handle_hover` becomes true
                        // on a viewport touch-down, even before movement slop is exceeded.
                        if p.in_view && fresh_zones && self.zones.handle_hover {
                            out.push(Event::PointerMoved(p.start));
                            out.push(button(p.start, PointerButton::Primary, true));
                            p.mode = Mode::Press;
                            return owner == Some(TouchOwner::Ui);
                        }
                        let in_core_scroll_start = fresh_zones
                            && self.zones.core_scroll.iter().any(|r| r.contains(p.start));
                        let slop = if in_core_scroll_start {
                            UI_TAP_SLOP
                        } else if p.in_view {
                            SLOP
                        } else if egui::Popup::is_any_open(ctx) {
                            POPUP_TAP_SLOP
                        } else {
                            UI_TAP_SLOP
                        };
                        if dist > slop {
                            let in_direct = fresh_zones && self.zones.direct_drag.iter().any(|r| r.contains(p.start));
                            let in_core_scroll = fresh_zones && !in_direct && self.zones.core_scroll.iter().any(|r| r.contains(p.start));
                            let defer_for_handle = frame_no <= p.start_frame.saturating_add(1)
                                || (frame_no <= p.start_frame.saturating_add(HANDLE_HOVER_DEFER_FRAMES)
                                    && elapsed < HANDLE_HOVER_DEFER_MAX);
                            if in_core_scroll {
                                // Finger landed inside a CoreGui plugin ScrollingFrame:
                                // scroll the list instead of orbiting the 3D camera or pressing.
                                out.push(Event::PointerMoved(p.start));
                                out.push(wheel(Vec2::ZERO, TouchPhase::Start));
                                out.push(wheel(pos - p.start, TouchPhase::Move));
                                p.last_scroll_pos = pos;
                                p.mode = Mode::Scroll;
                                self.pending_wheel_end = false;
                                ctx.request_repaint();
                            } else if p.in_view && (self.zones.handle_hover || self.zones.plugin_exclusive_mouse || in_direct) {
                                // Finger landed on a 3D transform gizmo, plugin
                                // ArcHandles / Handles ring, CoreGui plugin drag handle/slider,
                                // or an active exclusive-mouse plugin: drag with Primary
                                // instead of orbiting the camera!
                                // Emit only p.start on the press frame (no trailing
                                // PointerMoved(pos)) so step_adorns() and PluginMouse
                                // hit-test the exact touchdown point.
                                out.push(Event::PointerMoved(p.start));
                                out.push(button(p.start, PointerButton::Primary, true));
                                p.mode = Mode::Press;
                            } else if p.in_view && defer_for_handle {
                                // Defer Pending -> Look across up to HANDLE_HOVER_DEFER_FRAMES
                                // frames (capped at HANDLE_HOVER_DEFER_MAX beyond frame +1) so
                                // async plugin_tick and 3D gizmo hover checks can confirm
                                // handle_hover at p.start before falling back to Mode::Look.
                                ctx.request_repaint();
                            } else if p.in_view {
                                if self.rotation_locked {
                                    if elapsed >= HOLD && !p.moved_before_hold {
                                        out.push(Event::PointerMoved(p.start));
                                        out.push(button(p.start, PointerButton::Primary, true));
                                        out.push(Event::PointerMoved(pos));
                                        p.mode = Mode::Press;
                                    } else {
                                        // Camera rotation is locked: suppress right-button orbit
                                        // without turning the swipe into a tap on lift.
                                        p.mode = Mode::Done;
                                    }
                                } else {
                                    out.push(Event::PointerMoved(p.start));
                                    out.push(button(p.start, PointerButton::Secondary, true));
                                    out.push(Event::PointerMoved(pos));
                                    p.mode = Mode::Look;
                                }
                            } else if in_direct
                                || (elapsed >= HOLD
                                    && !p.moved_before_hold
                                    && !egui::Popup::is_any_open(ctx)
                                    && is_in_hold_drag(ctx, p.start))
                            {
                                // Explicit direct_drag handle (slider/splitter/title bar), or
                                // motionless hold >= HOLD on a hold_drag item (Toolbox card / Explorer row).
                                out.push(Event::PointerMoved(p.start));
                                out.push(button(p.start, PointerButton::Primary, true));
                                out.push(Event::PointerMoved(pos));
                                p.mode = Mode::Press;
                                if !in_direct {
                                    mark_hold_drag_triggered(ctx, p.start);
                                }
                            } else {
                                out.push(Event::PointerMoved(p.start));
                                out.push(wheel(Vec2::ZERO, TouchPhase::Start));
                                out.push(wheel(pos - p.start, TouchPhase::Move));
                                p.last_scroll_pos = pos;
                                p.mode = Mode::Scroll;
                                self.pending_wheel_end = false;
                                ctx.request_repaint();
                            }
                        }
                    }
                    Mode::Scroll => {
                        let delta = pos - p.last_scroll_pos;
                        if delta != Vec2::ZERO {
                            p.last_scroll_pos = pos;
                            // Keep pointer pinned to p.start so scrolling never stops if the finger
                            // leaves the panel and never leaks wheel events into the 3D viewport.
                            out.push(Event::PointerMoved(p.start));
                            out.push(wheel(delta, TouchPhase::Move));
                            ctx.request_repaint();
                        }
                    }
                    Mode::Look | Mode::Press => out.push(Event::PointerMoved(pos)),
                    Mode::Done => {
                        // Nothing came of the long press (no menu under the
                        // finger): a move from here is the hold-then-drag
                        // of a slow hand (a splitter, a window's title).
                        if !egui::Popup::is_any_open(ctx) && (pos - p.start).length() > SLOP {
                            out.push(Event::PointerMoved(p.start));
                            out.push(button(p.start, PointerButton::Primary, true));
                            out.push(Event::PointerMoved(pos));
                            p.mode = Mode::Press;
                        }
                    }
                    Mode::Multi => {}
                }
                return owner == Some(TouchOwner::Ui);
            }
            TouchPhase::End | TouchPhase::Cancel => {
                self.active.remove(&id);
                self.last_seen.remove(&id);
                self.foreign.remove(&id);
                self.foreign_last_seen.remove(&id);
                let owner = self.owners.remove(&id);
                if phase == TouchPhase::Cancel {
                    self.prune_stale_touches(now, CANCEL_ORPHAN_AGE, out);
                }
                if self.active_viewport_touches() == 0 {
                    self.viewport_multi_lock = false;
                }
                if self.ui_fingers.remove(&id) || self.zones.joystick_touch == Some(id) {
                    return false;
                }
                if self.game_fingers.remove(&id) {
                    self.push_game(GameTouch { id, phase, pos });
                    return true;
                }
                if let Some(s) = self.stick.filter(|s| s.id == id) {
                    self.stick = None;
                    self.sync_stick_keys(out);
                    // A quick touch that never deflected: a tap on the game's
                    // GUI there (a button in the corner), when no other
                    // finger is the pointer.
                    if !s.moved && phase == TouchPhase::End && now.duration_since(s.since) < HOLD && self.pointer.is_none() {
                        out.push(Event::PointerMoved(s.center));
                        out.push(button(s.center, PointerButton::Primary, true));
                        out.push(button(s.center, PointerButton::Primary, false));
                        self.gone = true;
                    }
                    return true;
                }
                if self.jump == Some(id) {
                    self.jump = None;
                    self.set_held(Key::Space, false, out);
                    return true;
                }
                let Some(p) = self.pointer.as_ref() else {
                    return owner == Some(TouchOwner::Ui);
                };
                if p.id != id {
                    return owner == Some(TouchOwner::Ui);
                }
                let p = self.pointer.take().expect("checked");
                // (the PointerGone follows at the next frame: `gone`)
                match p.mode {
                    Mode::Pending => {
                        if phase == TouchPhase::End {
                            out.push(Event::PointerMoved(p.start));
                            out.push(button(p.start, PointerButton::Primary, true));
                            out.push(button(p.start, PointerButton::Primary, false));
                        }
                        self.gone = true;
                    }
                    Mode::Scroll => {
                        if phase == TouchPhase::End {
                            let final_delta = pos - p.last_scroll_pos;
                            if final_delta != Vec2::ZERO {
                                out.push(Event::PointerMoved(p.start));
                                out.push(wheel(final_delta, TouchPhase::Move));
                            }
                        }
                        let vel = fling_velocity(&p.samples, now);
                        if phase == TouchPhase::End && vel.length() > FLING_STOP * 2.0 {
                            // Keep fling pinned to p.start (never p.pos) so a swipe
                            // that started on the top ribbon or a side panel and drifted
                            // over the 3D viewport never flings wheel events into the camera.
                            self.fling = Some(Fling { pos: p.start, vel, last: now });
                            ctx.request_repaint();
                        } else {
                            self.pending_wheel_end = true;
                            self.gone = true;
                            ctx.request_repaint();
                        }
                    }
                    Mode::Look => {
                        out.push(Event::PointerMoved(p.pos));
                        out.push(button(p.pos, PointerButton::Secondary, false));
                        self.gone = true;
                    }
                    Mode::Press => {
                        out.push(button(p.pos, PointerButton::Primary, false));
                        self.gone = true;
                    }
                    Mode::Multi | Mode::Done => self.gone = true,
                }
                owner == Some(TouchOwner::Ui)
            }
        }
    }

    /// Timers: the hold that turns a pending finger into a press, the
    /// handle check, the fling.
    fn tick(&mut self, ctx: &egui::Context, now: Instant, frame_no: u64, out: &mut Vec<Event>) {
        self.prune_stale_touches(now, STALE_TOUCH_TIMEOUT, out);
        // Play ended or switched to native game touch under a held stick or
        // jump: their keys come up immediately so Space/WASD never stick.
        if (self.stick.is_some() || self.jump.is_some())
            && self.zones_fresh(frame_no)
            && (!self.zones.playing || self.zones.game)
        {
            self.release_all(out);
        }
        // Play ended (or the game let go of the fingers) under the game's
        // fingers: they end for the game, and egui doesn't inherit them.
        if !self.game_fingers.is_empty() && self.zones_fresh(frame_no) && !(self.zones.playing && self.zones.game) {
            self.cancel_game_fingers();
        }
        if let Some(p) = self.pointer.as_mut() {
            if self.rotation_locked && p.mode == Mode::Look {
                out.push(Event::PointerMoved(p.pos));
                out.push(button(p.pos, PointerButton::Secondary, false));
                p.mode = Mode::Done;
            } else if p.mode == Mode::Pending {
                let held = now.duration_since(p.since);
                let on_handle = p.in_view && self.zones.frame == frame_no && self.zones.handle_hover;
                let defer_for_handle = frame_no <= p.start_frame.saturating_add(1)
                    || (frame_no <= p.start_frame.saturating_add(HANDLE_HOVER_DEFER_FRAMES)
                        && held < HANDLE_HOVER_DEFER_MAX);
                if p.in_view && (held >= HOLD || on_handle) {
                    // On the 3D view, lock into Primary press immediately once
                    // handle_hover confirms or HOLD elapses. Omit trailing
                    // PointerMoved(p.pos) on handle_hover so adornments hit-test p.start.
                    out.push(Event::PointerMoved(p.start));
                    out.push(button(p.start, PointerButton::Primary, true));
                    if !on_handle && p.pos != p.start {
                        out.push(Event::PointerMoved(p.pos));
                    }
                    p.mode = Mode::Press;
                } else if p.in_view && (p.pos - p.start).length() > SLOP && !defer_for_handle {
                    // Deferral window expired with no handle_hover confirmation:
                    // transition cleanly to Mode::Look (or suppress if rotation_locked).
                    if self.rotation_locked {
                        p.mode = Mode::Done;
                    } else {
                        out.push(Event::PointerMoved(p.start));
                        out.push(button(p.start, PointerButton::Secondary, true));
                        out.push(Event::PointerMoved(p.pos));
                        p.mode = Mode::Look;
                    }
                } else if !p.in_view
                    && held >= HOLD
                    && !p.moved_before_hold
                    && (p.pos - p.start).length() <= HOLD_DRAG_TOLERANCE
                    && !egui::Popup::is_any_open(ctx)
                    && is_in_hold_drag(ctx, p.start)
                {
                    // Steady hold >= HOLD on a hold_drag item (Toolbox card or movable
                    // Explorer row): immediately enter Primary press and signal the
                    // widget so drag-and-drop ghost feedback appears right away.
                    out.push(Event::PointerMoved(p.start));
                    out.push(button(p.start, PointerButton::Primary, true));
                    if p.pos != p.start {
                        out.push(Event::PointerMoved(p.pos));
                    }
                    p.mode = Mode::Press;
                    mark_hold_drag_triggered(ctx, p.start);
                    ctx.request_repaint();
                } else if !p.in_view && held >= LONG_PRESS {
                    // On the chrome a still finger is a right click where
                    // it landed (context menus); the press for a drag waits
                    // for the first move (`on_touch`), so nothing has
                    // touched the widget under it before its menu opens.
                    out.push(Event::PointerMoved(p.start));
                    out.push(button(p.start, PointerButton::Secondary, true));
                    out.push(button(p.start, PointerButton::Secondary, false));
                    p.mode = Mode::Done;
                } else if p.in_view && (p.pos - p.start).length() > SLOP {
                    ctx.request_repaint();
                } else {
                    let hold_drag_eligible = !p.in_view
                        && !p.moved_before_hold
                        && !egui::Popup::is_any_open(ctx)
                        && is_in_hold_drag(ctx, p.start);
                    let next = if p.in_view || hold_drag_eligible { HOLD } else { LONG_PRESS };
                    ctx.request_repaint_after(next.saturating_sub(held).max(Duration::from_millis(16)));
                }
            }
        }
        if let Some(f) = self.fling.as_mut() {
            let dt = now.duration_since(f.last).as_secs_f32().min(0.1);
            f.last = now;
            let step = f.vel * dt;
            f.vel *= (-FLING_DECAY * dt).exp();
            out.push(Event::PointerMoved(f.pos));
            out.push(wheel(step, TouchPhase::Move));
            if f.vel.length() < FLING_STOP {
                self.fling = None;
                self.pending_wheel_end = true;
                self.gone = true;
            }
            ctx.request_repaint();
        }
    }

    fn set_held(&mut self, key: Key, down: bool, out: &mut Vec<Event>) {
        let was = self.held.contains(&key);
        if down && !was {
            self.held.insert(key);
            out.push(key_event(key, true));
        } else if !down && was {
            self.held.remove(&key);
            out.push(key_event(key, false));
        }
    }

    fn sync_stick_keys(&mut self, out: &mut Vec<Event>) {
        let want = self.stick.map(|s| s.keys()).unwrap_or_default();
        for k in [Key::W, Key::A, Key::S, Key::D] {
            self.set_held(k, want.contains(&k), out);
        }
    }

    /// Switches the layer off or on. Off, the frame's events reach egui
    /// as winit made them: the Start Page is plain egui (scroll areas
    /// that scroll by drag, cards that are taps, long presses for menus)
    /// with nothing of the editor's to tell a scroll from a drag for.
    /// Switching off lets go of everything held (the events go in front
    /// of this frame's); fingers down at a switch stay egui's until they
    /// lift, so no press is left half delivered.
    pub fn set_enabled(&mut self, on: bool, raw: &mut egui::RawInput) {
        if on == !self.off {
            return;
        }
        self.off = !on;
        if on {
            let now = Instant::now();
            self.foreign.retain(|id| {
                self.foreign_last_seen
                    .get(id)
                    .is_some_and(|t| now.saturating_duration_since(*t) < STALE_FOREIGN_TIMEOUT)
            });
            self.foreign_last_seen.retain(|id, _| self.foreign.contains(id));
            return;
        }
        let mut out: Vec<Event> = Vec::new();
        self.let_go(&mut out);
        let now = Instant::now();
        let down = std::mem::take(&mut self.active);
        for id in down {
            self.foreign.insert(id);
            self.foreign_last_seen.insert(id, now);
        }
        if !out.is_empty() {
            out.append(&mut raw.events);
            raw.events = out;
        }
    }

    /// Whether the layer is rewriting events (not switched off).
    pub fn enabled(&self) -> bool {
        !self.off
    }

    /// Whether `Touch::filter` is actively rewriting touch events (enabled and
    /// not bypassed by any remaining pre-switch `foreign` touches).
    pub fn is_filtering(&self) -> bool {
        !self.off && self.foreign.is_empty()
    }

    /// Whether touch camera rotation (`Mode::Look`) is locked off.
    pub fn rotation_locked(&self) -> bool {
        self.rotation_locked
    }

    /// Sets touch camera rotation lock. Persists across frames, gesture restarts,
    /// and (on non-test builds) across sessions via [`set_touch_rotation_lock`].
    pub fn set_rotation_locked(&mut self, locked: bool) {
        self.rotation_locked = locked;
        #[cfg(not(test))]
        set_touch_rotation_lock(locked);
    }

    /// Toggles touch camera rotation lock and returns the new locked state.
    pub fn toggle_rotation_locked(&mut self) -> bool {
        let next = !self.rotation_locked;
        self.set_rotation_locked(next);
        next
    }

    /// Loads the rotation lock preference from `path` into this `Touch` instance.
    pub fn load_rotation_lock(&mut self, path: &std::path::Path) -> bool {
        let locked = load_rotation_lock_from(path);
        self.rotation_locked = locked;
        locked
    }

    /// Saves this `Touch` instance's rotation lock preference to `path`.
    pub fn save_rotation_lock(&self, path: &std::path::Path) -> std::io::Result<()> {
        save_rotation_lock_to(path, self.rotation_locked)
    }

    /// Ends whatever is in progress the way a lift would, without a tap:
    /// the held keys, a press or look's button, a scroll or fling's wheel.
    fn release_pointer_and_optionally_orphan(
        &mut self,
        old_id: TouchId,
        remove_orphan: bool,
        out: &mut Vec<Event>,
    ) {
        if let Some(p) = self.pointer.take() {
            match p.mode {
                Mode::Pending | Mode::Multi | Mode::Done => {}
                Mode::Scroll => out.push(wheel(Vec2::ZERO, TouchPhase::End)),
                Mode::Look => {
                    out.push(Event::PointerMoved(p.pos));
                    out.push(button(p.pos, PointerButton::Secondary, false));
                }
                Mode::Press => out.push(button(p.pos, PointerButton::Primary, false)),
            }
        }
        if remove_orphan {
            self.active.remove(&old_id);
            self.owners.remove(&old_id);
            self.last_seen.remove(&old_id);
            if self.active_viewport_touches() == 0 {
                self.viewport_multi_lock = false;
            }
        }
    }

    /// Prunes orphaned `Ui` / `Viewport` touches that have had no events for at least
    /// `max_age` (never expires Playtest `Game`/`PlayStick`/`PlayJump`/`EditorJoystick`
    /// controls that may legitimately be held still).
    fn prune_stale_touches(&mut self, now: Instant, max_age: Duration, out: &mut Vec<Event>) {
        let stale_ids: Vec<TouchId> = self
            .active
            .iter()
            .copied()
            .filter(|id| {
                let owner = self.owners.get(id).copied();
                let is_orphaned_play = matches!(
                    owner,
                    Some(TouchOwner::Game | TouchOwner::PlayStick | TouchOwner::PlayJump)
                ) && (!self.zones.playing
                    || (owner == Some(TouchOwner::Game) && !self.game_fingers.contains(id)));
                let is_ui_or_viewport = matches!(
                    owner,
                    None | Some(TouchOwner::Ui | TouchOwner::Viewport)
                );
                if is_orphaned_play {
                    return true;
                }
                if !is_ui_or_viewport {
                    return false;
                }
                self.last_seen
                    .get(id)
                    .is_none_or(|t| now.saturating_duration_since(*t) >= max_age)
            })
            .collect();
        if stale_ids.is_empty() {
            return;
        }
        for id in stale_ids {
            self.active.remove(&id);
            self.owners.remove(&id);
            self.last_seen.remove(&id);
            if self.pointer.as_ref().is_some_and(|p| p.id == id) {
                self.release_pointer_and_optionally_orphan(id, false, out);
                out.push(Event::PointerGone);
            }
        }
        if self.active_viewport_touches() == 0 {
            self.viewport_multi_lock = false;
        }
    }

    fn let_go(&mut self, out: &mut Vec<Event>) {
        self.ui_fingers.clear();
        self.owners.clear();
        self.last_seen.clear();
        self.viewport_multi_lock = false;
        self.release_all(out);
        self.cancel_game_fingers();
        if let Some(p) = self.pointer.take() {
            match p.mode {
                Mode::Pending | Mode::Multi | Mode::Done => {}
                Mode::Scroll => out.push(wheel(Vec2::ZERO, TouchPhase::End)),
                Mode::Look => {
                    out.push(Event::PointerMoved(p.pos));
                    out.push(button(p.pos, PointerButton::Secondary, false));
                }
                Mode::Press => out.push(button(p.pos, PointerButton::Primary, false)),
            }
            out.push(Event::PointerGone);
        }
        self.gone = false;
        if std::mem::take(&mut self.pending_wheel_end) {
            out.push(wheel(Vec2::ZERO, TouchPhase::End));
        }
        if self.fling.take().is_some() {
            out.push(wheel(Vec2::ZERO, TouchPhase::End));
            out.push(Event::PointerGone);
        }
    }

    /// Lets go of everything (the window lost focus, Play stopped).
    pub fn release_all(&mut self, out: &mut Vec<Event>) {
        self.stick = None;
        self.jump = None;
        for k in [Key::W, Key::A, Key::S, Key::D, Key::Space] {
            self.set_held(k, false, out);
        }
    }

    fn push_game(&mut self, t: GameTouch) {
        if self.game_events.len() >= GAME_EVENTS_MAX {
            // Nobody is reading: keep the ends, drop the moves.
            self.game_events.retain(|e| matches!(e.phase, TouchPhase::End | TouchPhase::Cancel));
            if self.game_events.len() >= GAME_EVENTS_MAX {
                self.game_events.clear();
            }
        }
        self.game_events.push(t);
    }

    /// Ends every finger the game has, as a cancel, and releases its active/owner tracking.
    fn cancel_game_fingers(&mut self) {
        for id in std::mem::take(&mut self.game_fingers) {
            let pos = self.game_events.iter().rev().find(|e| e.id == id).map(|e| e.pos).unwrap_or(Pos2::ZERO);
            self.push_game(GameTouch { id, phase: TouchPhase::Cancel, pos });
            self.active.remove(&id);
            self.owners.remove(&id);
            self.last_seen.remove(&id);
        }
    }

    /// Resets play-mode touch state cleanly when stopping Playtest so no
    /// `TouchOwner::Game` / `PlayStick` / `PlayJump` or viewport drag lock survives.
    pub fn reset_for_play_stop(&mut self) {
        self.zones.playing = false;
        self.zones.game = false;
        self.game_fingers.clear();
        self.game_events.clear();
        self.stick = None;
        self.jump = None;
        self.fling = None;
        self.pending_wheel_end = false;
        self.viewport_multi_lock = false;
        let play_ids: Vec<TouchId> = self
            .owners
            .iter()
            .filter_map(|(id, owner)| {
                matches!(
                    owner,
                    TouchOwner::Game | TouchOwner::PlayStick | TouchOwner::PlayJump
                )
                .then_some(*id)
            })
            .collect();
        for id in play_ids {
            self.owners.remove(&id);
            self.active.remove(&id);
            self.last_seen.remove(&id);
        }
        if let Some(p) = self.pointer.as_ref() {
            if p.in_view || matches!(p.mode, Mode::Look | Mode::Multi) {
                let id = p.id;
                self.pointer = None;
                self.active.remove(&id);
                self.owners.remove(&id);
                self.last_seen.remove(&id);
            }
        }
    }

    /// The game's fingers' events since the last call ([`Zones::game`]),
    /// in the order they came.
    pub fn take_game_events(&mut self) -> Vec<GameTouch> {
        std::mem::take(&mut self.game_events)
    }

    /// Whether `id` is a finger the game has now.
    pub fn is_game_finger(&self, id: TouchId) -> bool {
        self.game_fingers.contains(&id)
    }

    /// The pointer finger's mode, for the viewport (a look in progress
    /// hides the hover outline, for one).
    pub fn mode(&self) -> Option<Mode> {
        self.pointer.as_ref().map(|p| p.mode)
    }

    /// Whether a finger is on the screen.
    pub fn any(&self) -> bool {
        !self.active.is_empty()
    }

    /// Whether the jump button is held.
    pub fn jumping(&self) -> bool {
        self.jump.is_some()
    }

    /// Locked owner of touch `id`, if active.
    pub fn owner(&self, id: TouchId) -> Option<TouchOwner> {
        self.owners.get(&id).copied()
    }

    /// Whether `id` is locked to UI chrome/overlays (never allowed to drive the 3D viewport).
    /// Returns true if `id` is currently pressed down on screen.
    pub fn is_touch_active(&self, id: TouchId) -> bool {
        self.active.contains(&id)
    }

    pub fn is_ui_touch(&self, id: TouchId) -> bool {
        self.owners.get(&id) == Some(&TouchOwner::Ui)
    }

    /// Whether any currently active touch is locked to UI chrome/overlays.
    pub fn any_ui_touch(&self) -> bool {
        self.owners.values().any(|o| *o == TouchOwner::Ui)
    }

    /// Whether the active touch pointer started in UI chrome/overlays (not on the 3D view).
    pub fn has_ui_pointer(&self) -> bool {
        self.pointer.as_ref().is_some_and(|p| !p.in_view)
    }

    /// Whether a touch scroll or fling originating from UI chrome (such as the top
    /// ribbon, Explorer, Properties, or Toolbox) is currently emitting wheel events.
    pub fn is_scroll_from_ui(&self) -> bool {
        self.fling.is_some()
            || self.pointer.as_ref().is_some_and(|p| !p.in_view && p.mode == Mode::Scroll)
    }

    /// Draws the Play controls over the game view: the jump button in its
    /// corner, the stick's base and knob while a finger holds it.
    pub fn paint(&self, painter: &egui::Painter) {
        use egui::{Color32, Stroke, StrokeKind};
        if !self.zones.playing || self.zones.game || kbm_active() {
            return;
        }
        let dim = Color32::from_rgba_unmultiplied(255, 255, 255, 40);
        let edge = Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 110));
        let lit = Color32::from_rgba_unmultiplied(255, 255, 255, 90);
        if let Some(j) = self.zones.jump {
            let fill = if self.jump.is_some() { lit } else { dim };
            painter.rect(j, j.width() * 0.5, fill, edge, StrokeKind::Inside);
            painter.text(
                j.center(),
                egui::Align2::CENTER_CENTER,
                // (U+2B06, in the bundled fonts; tests/ui_glyphs.rs)
                "⬆",
                egui::FontId::proportional(26.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, 190),
            );
        }
        if let Some(s) = self.stick {
            painter.circle(s.center, STICK_RADIUS, dim, edge);
            painter.circle(s.knob(), STICK_RADIUS * 0.45, lit, edge);
        }
    }
}

/// Whether the game gets the fingers (touch identity: the module doc,
/// src/play_game.rs "Fingers in Play"): on Android unless `ROSTUDIO_TOUCH=0`,
/// elsewhere with `ROSTUDIO_TOUCH=1` (a touch-screen laptop; the game then
/// reports UserInputService.TouchEnabled and PreferredInput Touch too).
static HAS_HW_KB: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HAS_HW_MOUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CAPTURED_HW_MOUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static ACTIVE_KBM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_hardware_kbm(keyboard: bool, mouse: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    let effective_mouse = mouse || CAPTURED_HW_MOUSE.load(Relaxed);
    let prev = HAS_HW_KB.swap(keyboard, Relaxed) || HAS_HW_MOUSE.swap(effective_mouse, Relaxed);
    let now = keyboard || effective_mouse;
    // Do not auto-enable ACTIVE_KBM on boot (many Android phones expose phantom
    // virtual keyboard/mouse devices like fingerprint/media sensors); only clear
    // it when hardware KBM disconnects, and let real external KBM events turn it on.
    if !now && prev {
        ACTIVE_KBM.store(false, Relaxed);
    }
}

pub fn set_captured_hardware_mouse(active: bool) {
    use std::sync::atomic::Ordering::Relaxed;
    CAPTURED_HW_MOUSE.store(active, Relaxed);
    if active {
        HAS_HW_MOUSE.store(true, Relaxed);
        ACTIVE_KBM.store(true, Relaxed);
    } else {
        ACTIVE_KBM.store(false, Relaxed);
    }
}

pub fn captured_hardware_mouse() -> bool {
    CAPTURED_HW_MOUSE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn has_hardware_keyboard() -> bool {
    HAS_HW_KB.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn has_hardware_mouse() -> bool {
    HAS_HW_MOUSE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_kbm_active(on: bool) {
    ACTIVE_KBM.store(on, std::sync::atomic::Ordering::Relaxed);
}

static MODAL_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static IME_RESIZING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Updates the global modal-open flag read by `Touch::filter`, `viewport_ui`, and `game_view`.
pub fn set_modal_open(open: bool) {
    MODAL_OPEN.store(open, std::sync::atomic::Ordering::Relaxed);
}

/// Returns true while any modal dialog, color picker, sequence editor, or popup is open.
pub fn is_modal_open() -> bool {
    MODAL_OPEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Updates the transient IME resize-settle guard set by `src/android/keyboard.rs`.
pub fn set_ime_resizing(resizing: bool) {
    IME_RESIZING.store(resizing, std::sync::atomic::Ordering::Relaxed);
}

/// Returns true briefly while the Android soft keyboard is resizing the viewport.
pub fn is_ime_resizing() -> bool {
    IME_RESIZING.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn kbm_active() -> bool {
    ACTIVE_KBM.load(std::sync::atomic::Ordering::Relaxed)
}

fn env_touch_override() -> Option<bool> {
    static ENV: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *ENV.get_or_init(|| match std::env::var("ROSTUDIO_TOUCH").as_deref() {
        Ok("0") | Ok("off") | Ok("false") => Some(false),
        Ok("1") | Ok("on") | Ok("true") => Some(true),
        _ => None,
    })
}

pub fn game_touch() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_GAME_TOUCH.with(|c| c.get()) {
        return v;
    }
    if crate::gui::Gui::device_emulator_enabled() {
        return crate::gui::Gui::device_emulator_is_touch();
    }
    match env_touch_override() {
        Some(v) => v,
        None => cfg!(target_os = "android") && !kbm_active(),
    }
}

#[cfg(test)]
thread_local! {
    /// A test's answer for [`game_touch`] on its own thread (the process
    /// setting is read once; runtime.rs `soft_keyboard_reaches_the_scripts`).
    pub static TEST_GAME_TOUCH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// The soft keyboard over the game's view, for the scripts:
/// `UserInputService.OnScreenKeyboardVisible / Position / Size`
/// (runtime_ext.rs `device_prop`). In the game's coordinates (what
/// `InputObject.Position` and `AbsolutePosition` use: points from the
/// view's top-left, below the top inset), as Roblox's client reports
/// them. Written each frame by the viewport (`Editor::keyboard_pan`) on
/// Android while a game TextBox is typed into; `None` otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoftKeyboard {
    /// Its top-left corner.
    pub x: f32,
    pub y: f32,
    /// Its size.
    pub w: f32,
    pub h: f32,
}

static SOFT_KEYBOARD: std::sync::Mutex<Option<SoftKeyboard>> = std::sync::Mutex::new(None);

pub fn set_soft_keyboard(k: Option<SoftKeyboard>) {
    *SOFT_KEYBOARD.lock().unwrap_or_else(|e| e.into_inner()) = k;
}

/// Where the soft keyboard lies over the game's view (`None`: it is down).
pub fn soft_keyboard() -> Option<SoftKeyboard> {
    *SOFT_KEYBOARD.lock().unwrap_or_else(|e| e.into_inner())
}

static TOUCH_ROTATION_LOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TOUCH_ROTATION_LOCK_INIT: std::sync::Once = std::sync::Once::new();

/// Path to the persisted touch rotation lock preference file.
pub fn rotation_lock_pref_path() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("ROSTUDIO_CONFIG_DIR").filter(|s| !s.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("touch_rotation_lock"));
    }
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("rostudio").join("touch_rotation_lock"));
    }
    if let Some(dir) = std::env::var_os("APPDATA").filter(|s| !s.is_empty()) {
        return Some(std::path::PathBuf::from(dir).join("rostudio").join("touch_rotation_lock"));
    }
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".config").join("rostudio").join("touch_rotation_lock"))
}

/// Reads the persisted rotation lock boolean from `path` (defaults to `false`).
pub fn load_rotation_lock_from(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| {
            let trimmed = s.trim();
            trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
        })
        .unwrap_or(false)
}

/// Writes the rotation lock boolean to `path`, creating parent directories as needed.
pub fn save_rotation_lock_to(path: &std::path::Path, locked: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, if locked { "1
" } else { "0
" })
}

fn ensure_touch_rotation_lock_loaded() {
    TOUCH_ROTATION_LOCK_INIT.call_once(|| {
        if let Some(path) = rotation_lock_pref_path() {
            let locked = load_rotation_lock_from(&path);
            TOUCH_ROTATION_LOCK.store(locked, std::sync::atomic::Ordering::Relaxed);
        }
    });
}

/// Process-wide persisted touch rotation lock preference.
pub fn touch_rotation_lock() -> bool {
    ensure_touch_rotation_lock_loaded();
    TOUCH_ROTATION_LOCK.load(std::sync::atomic::Ordering::Relaxed)
}

/// Updates and persists the process-wide touch rotation lock preference.
pub fn set_touch_rotation_lock(locked: bool) {
    ensure_touch_rotation_lock_loaded();
    TOUCH_ROTATION_LOCK.store(locked, std::sync::atomic::Ordering::Relaxed);
    if let Some(path) = rotation_lock_pref_path() {
        let _ = save_rotation_lock_to(&path, locked);
    }
}

/// Toggles and persists the process-wide touch rotation lock preference,
/// returning the new locked state.
pub fn toggle_touch_rotation_lock() -> bool {
    let next = !touch_rotation_lock();
    set_touch_rotation_lock(next);
    next
}

/// Speed over the last ~100 ms of samples (points / s).
fn fling_velocity(samples: &VecDeque<(Instant, Pos2)>, now: Instant) -> Vec2 {
    let Some(&(t_last, p_last)) = samples.back() else { return Vec2::ZERO };
    // A finger that stopped before lifting doesn't fling.
    if now.duration_since(t_last) > Duration::from_millis(80) {
        return Vec2::ZERO;
    }
    let first = samples.iter().find(|(t, _)| t_last.duration_since(*t) <= FLING_WINDOW).copied();
    match first {
        Some((t0, p0)) if t_last > t0 => (p_last - p0) / t_last.duration_since(t0).as_secs_f32(),
        _ => Vec2::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch { device_id: egui::TouchDeviceId(0), id: TouchId(id), phase, pos, force: None }
    }

    fn run(t: &mut Touch, ctx: &egui::Context, events: Vec<Event>) -> Vec<Event> {
        let mut raw = egui::RawInput { events, ..Default::default() };
        t.filter(ctx, &mut raw, 1);
        raw.events
    }

    #[test]
    fn a_moving_finger_scrolls_and_never_presses() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let a = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 100.0)), Event::PointerMoved(Pos2::new(100.0, 100.0)), button(Pos2::new(100.0, 100.0), PointerButton::Primary, true)]);
        assert!(!a.iter().any(|e| matches!(e, Event::PointerButton { .. })), "{a:?}");
        let b = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(100.0, 130.0))]);
        let wheel_y: f32 = b
            .iter()
            .filter_map(|e| match e {
                Event::MouseWheel { delta, .. } => Some(delta.y),
                _ => None,
            })
            .sum();
        assert!((wheel_y - 30.0).abs() < 1e-3, "{b:?}");
        let c = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(100.0, 130.0))]);
        assert!(!c.iter().any(|e| matches!(e, Event::PointerButton { .. })), "{c:?}");
    }

    #[test]
    fn switched_off_events_pass_untouched_and_a_finger_down_at_the_switch_stays_egui_s() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let mut raw = egui::RawInput::default();
        t.set_enabled(false, &mut raw);
        assert!(raw.events.is_empty());
        // Off: winit's stand-in pointer events reach egui as they are.
        let events = vec![touch(1, TouchPhase::Start, Pos2::new(10.0, 10.0)), Event::PointerMoved(Pos2::new(10.0, 10.0)), button(Pos2::new(10.0, 10.0), PointerButton::Primary, true)];
        let out = run(&mut t, &ctx, events.clone());
        assert_eq!(format!("{out:?}"), format!("{events:?}"));
        assert!(!t.any());
        // Switched on with that finger still down: its events (and the
        // release winit makes for it) still pass; the next finger is ours.
        t.set_enabled(true, &mut raw);
        let events = vec![touch(1, TouchPhase::End, Pos2::new(10.0, 10.0)), button(Pos2::new(10.0, 10.0), PointerButton::Primary, false), Event::PointerGone];
        let out = run(&mut t, &ctx, events.clone());
        assert_eq!(format!("{out:?}"), format!("{events:?}"));
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(10.0, 10.0)), button(Pos2::new(10.0, 10.0), PointerButton::Primary, true)]);
        assert!(!out.iter().any(|e| matches!(e, Event::PointerButton { .. })), "{out:?}");
        assert!(t.any());
    }

    #[test]
    fn switching_off_lets_go_of_a_press_in_front_of_the_frame() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones { viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 500.0)), frame: 1, ..Default::default() };
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(10.0, 10.0))]);
        std::thread::sleep(HOLD + Duration::from_millis(20));
        let out = run(&mut t, &ctx, vec![]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { pressed: true, .. })), "{out:?}");
        let mut raw = egui::RawInput { events: vec![touch(1, TouchPhase::Move, Pos2::new(20.0, 10.0))], ..Default::default() };
        t.set_enabled(false, &mut raw);
        assert!(matches!(raw.events[0], Event::PointerButton { button: PointerButton::Primary, pressed: false, .. }), "{:?}", raw.events);
        assert!(matches!(raw.events[1], Event::PointerGone), "{:?}", raw.events);
        assert!(matches!(raw.events.last(), Some(Event::Touch { .. })), "{:?}", raw.events);
        assert!(t.mode().is_none() && !t.any());
    }

    #[test]
    fn a_still_finger_lifted_is_a_tap() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(10.0, 10.0))]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(12.0, 11.0))]);
        let presses: Vec<bool> = out
            .iter()
            .filter_map(|e| match e {
                Event::PointerButton { button: PointerButton::Primary, pressed, .. } => Some(*pressed),
                _ => None,
            })
            .collect();
        assert_eq!(presses, vec![true, false]);
        // The pointer stays where the release was for the rest of the frame
        // (`Response::hover_pos` for the release) and leaves at the next.
        assert!(!out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        let next = run(&mut t, &ctx, vec![]);
        assert!(matches!(next.first(), Some(Event::PointerGone)), "{next:?}");
        // Once.
        let after = run(&mut t, &ctx, vec![]);
        assert!(!after.iter().any(|e| matches!(e, Event::PointerGone)), "{after:?}");
    }

    #[test]
    fn a_tap_followed_by_a_finger_in_the_same_frame_owes_no_pointer_gone() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(10.0, 10.0))]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(10.0, 10.0)), touch(2, TouchPhase::Start, Pos2::new(30.0, 30.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        let next = run(&mut t, &ctx, vec![]);
        assert!(!next.iter().any(|e| matches!(e, Event::PointerGone)), "{next:?}");
        assert!(t.any());
    }

    fn buttons(out: &[Event]) -> Vec<(PointerButton, bool)> {
        out.iter()
            .filter_map(|e| match e {
                Event::PointerButton { button, pressed, .. } => Some((*button, *pressed)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn on_the_chrome_a_still_finger_is_a_right_click_and_nothing_before() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let at = Pos2::new(10.0, 10.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, at)]);
        std::thread::sleep(HOLD + Duration::from_millis(20));
        // Held past the hold: still no press (a selection under the finger
        // stays for the menu).
        let out = run(&mut t, &ctx, vec![]);
        assert!(buttons(&out).is_empty(), "{out:?}");
        assert_eq!(t.mode(), Some(Mode::Pending));
        std::thread::sleep(LONG_PRESS.saturating_sub(HOLD));
        let out = run(&mut t, &ctx, vec![]);
        assert_eq!(buttons(&out), vec![(PointerButton::Secondary, true), (PointerButton::Secondary, false)], "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == at)), "{out:?}");
        assert_eq!(t.mode(), Some(Mode::Done));
        // The lift is neither a tap nor a release; the pointer leaves at
        // the next frame.
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, at)]);
        assert!(buttons(&out).is_empty(), "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        assert!(t.mode().is_none());
        let next = run(&mut t, &ctx, vec![]);
        assert!(matches!(next.first(), Some(Event::PointerGone)), "{next:?}");
    }

    #[test]
    fn a_long_press_that_opened_nothing_still_drags_when_moved() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let at = Pos2::new(10.0, 10.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, at)]);
        std::thread::sleep(LONG_PRESS + Duration::from_millis(20));
        let out = run(&mut t, &ctx, vec![]);
        assert_eq!(buttons(&out), vec![(PointerButton::Secondary, true), (PointerButton::Secondary, false)], "{out:?}");
        assert_eq!(t.mode(), Some(Mode::Done));
        // No popup opened (a plain egui context): the move is a drag.
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(60.0, 10.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true)], "{out:?}");
        assert_eq!(t.mode(), Some(Mode::Press));
    }

    #[test]
    fn on_the_chrome_a_held_finger_that_moves_scrolls_unless_direct_drag() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let at = Pos2::new(10.0, 10.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, at)]);
        std::thread::sleep(HOLD + Duration::from_millis(20));
        run(&mut t, &ctx, vec![]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(40.0, 10.0))]);
        assert!(buttons(&out).is_empty(), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::MouseWheel { phase: TouchPhase::Move, .. })), "{out:?}");
        assert_eq!(t.mode(), Some(Mode::Scroll));
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(40.0, 10.0))]);
        assert!(!out.iter().any(|e| matches!(e, Event::MouseWheel { phase: TouchPhase::End, .. })), "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        let next = run(&mut t, &ctx, vec![]);
        assert!(matches!(next.first(), Some(Event::MouseWheel { phase: TouchPhase::End, .. })), "{next:?}");
        assert!(next.iter().any(|e| matches!(e, Event::PointerGone)), "{next:?}");
    }

    #[test]
    fn hold_drag_rect_promotes_steady_hold_to_primary_drag_while_swipe_still_scrolls() {
        let ctx = egui::Context::default();
        let card = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(120.0, 120.0));

        // 1. Immediate swipe over a hold_drag rect still scrolls smoothly.
        let mut t = Touch::default();
        register_hold_drag_rect(&ctx, card);
        let at = Pos2::new(40.0, 40.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, at)]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(40.0, 80.0))]);
        assert_eq!(t.mode(), Some(Mode::Scroll));
        assert!(buttons(&out).is_empty(), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::MouseWheel { phase: TouchPhase::Move, .. })), "{out:?}");
        assert!(take_hold_drag_triggered(&ctx, |p| card.contains(p)).is_none());

        // 2. Steady hold >= HOLD within tolerance promotes to Mode::Press and sets trigger.
        let mut t2 = Touch::default();
        register_hold_drag_rect(&ctx, card);
        run(&mut t2, &ctx, vec![touch(2, TouchPhase::Start, at)]);
        // Slight finger wobble (< 10px) must not cancel the hold.
        run(&mut t2, &ctx, vec![touch(2, TouchPhase::Move, Pos2::new(45.0, 44.0))]);
        std::thread::sleep(HOLD + Duration::from_millis(25));
        let out = run(&mut t2, &ctx, vec![]);
        assert_eq!(t2.mode(), Some(Mode::Press), "steady hold on hold_drag rect must enter Mode::Press");
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true)], "{out:?}");
        assert_eq!(take_hold_drag_triggered(&ctx, |p| card.contains(p)), Some(at));
        // Subsequent finger motion emits PointerMoved, not MouseWheel.
        let move_out = run(&mut t2, &ctx, vec![touch(2, TouchPhase::Move, Pos2::new(300.0, 200.0))]);
        assert!(move_out.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == Pos2::new(300.0, 200.0))), "{move_out:?}");
        assert!(!move_out.iter().any(|e| matches!(e, Event::MouseWheel { .. })), "{move_out:?}");
        let end_out = run(&mut t2, &ctx, vec![touch(2, TouchPhase::End, Pos2::new(300.0, 200.0))]);
        assert_eq!(buttons(&end_out), vec![(PointerButton::Primary, false)], "{end_out:?}");
    }

    #[test]
    fn on_the_view_a_moving_finger_is_a_right_drag() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones { viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 500.0)), frame: 1, ..Default::default() };
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 100.0))]);
        // Frames within HANDLE_HOVER_DEFER_FRAMES (frames 2..=4) still defer Pending -> Look
        // so the viewport and async plugin_tick can hover-test 3D gizmos/adornments at p.start.
        t.zones.frame = 2;
        let mut raw_defer = egui::RawInput { events: vec![touch(1, TouchPhase::Move, Pos2::new(125.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_defer, 2);
        assert_eq!(t.mode(), Some(Mode::Pending), "{:?}", raw_defer.events);
        assert!(buttons(&raw_defer.events).is_empty(), "{:?}", raw_defer.events);
        // Frame start_frame + HANDLE_HOVER_DEFER_FRAMES + 1 (frame 5) completes deferral and enters Mode::Look.
        t.zones.frame = 5;
        let mut raw = egui::RawInput { events: vec![touch(1, TouchPhase::Move, Pos2::new(140.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw, 5);
        let out = raw.events;
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, pressed: true, .. })), "{out:?}");
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(140.0, 100.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, pressed: false, .. })), "{out:?}");
    }

    #[test]
    fn the_stick_holds_movement_keys() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 400.0));
        t.zones = Zones {
            viewport: view,
            playing: true,
            stick: Some(Rect::from_min_max(Pos2::new(0.0, 200.0), Pos2::new(300.0, 400.0))),
            jump: Some(Rect::from_min_max(Pos2::new(700.0, 300.0), Pos2::new(800.0, 400.0))),
            frame: 1,
            ..Default::default()
        };
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 300.0))]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(100.0, 240.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::W, pressed: true, .. })), "{out:?}");
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(750.0, 350.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: true, .. })), "{out:?}");
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(100.0, 240.0)), touch(2, TouchPhase::End, Pos2::new(750.0, 350.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::W, pressed: false, .. })), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: false, .. })), "{out:?}");
        assert!(t.held.is_empty());
    }

    fn play_zones_for_tests() -> Zones {
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 400.0));
        let (stick, jump) = play_zones(view);
        Zones { viewport: view, playing: true, stick, jump, frame: 1, ..Default::default() }
    }

    #[test]
    fn control_fingers_stay_out_of_eguis_touch_stream() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = play_zones_for_tests();
        let jump = t.zones.jump.unwrap().center();
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, jump)]);
        assert!(!out.iter().any(|e| matches!(e, Event::Touch { .. })), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: true, .. })), "{out:?}");
        // A look finger alongside keeps its own touch event (egui's gestures).
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(600.0, 100.0))]);
        assert!(out.iter().any(|e| matches!(e, Event::Touch { .. })), "{out:?}");
    }

    #[test]
    fn a_quick_touch_in_the_stick_zone_is_a_tap() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = play_zones_for_tests();
        let at = t.zones.stick.unwrap().center();
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, at)]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, at + Vec2::new(2.0, -3.0))]);
        let presses: Vec<bool> = out
            .iter()
            .filter_map(|e| match e {
                Event::PointerButton { button: PointerButton::Primary, pressed, .. } => Some(*pressed),
                _ => None,
            })
            .collect();
        assert_eq!(presses, vec![true, false], "{out:?}");
        assert!(!out.iter().any(|e| matches!(e, Event::Key { .. })), "{out:?}");
    }

    #[test]
    fn game_fingers_go_to_the_game_and_never_to_egui() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones { viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 400.0)), playing: true, game: true, frame: 1, ..Default::default() };
        let start = vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 300.0)), Event::PointerMoved(Pos2::new(100.0, 300.0)), button(Pos2::new(100.0, 300.0), PointerButton::Primary, true)];
        let out = run(&mut t, &ctx, start);
        assert!(out.is_empty(), "{out:?}");
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(160.0, 300.0)), touch(2, TouchPhase::Start, Pos2::new(700.0, 350.0))]);
        assert!(out.is_empty(), "{out:?}");
        assert!(t.is_game_finger(TouchId(1)) && t.is_game_finger(TouchId(2)));
        let got = t.take_game_events();
        let phases: Vec<(u64, TouchPhase)> = got.iter().map(|g| (g.id.0, g.phase)).collect();
        assert_eq!(phases, vec![(1, TouchPhase::Start), (1, TouchPhase::Move), (2, TouchPhase::Start)]);
        assert_eq!(got[1].pos, Pos2::new(160.0, 300.0));
        // No stick keys, no pointer: the game draws its own controls.
        assert!(t.held.is_empty() && t.pointer.is_none());
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(160.0, 300.0))]);
        assert!(out.is_empty(), "{out:?}");
        assert!(!t.is_game_finger(TouchId(1)) && t.is_game_finger(TouchId(2)));
        // Play ends under the second finger: it is cancelled for the game.
        t.zones.playing = false;
        let out = run(&mut t, &ctx, vec![]);
        assert!(out.is_empty(), "{out:?}");
        let got = t.take_game_events();
        let phases: Vec<(u64, TouchPhase)> = got.iter().map(|g| (g.id.0, g.phase)).collect();
        assert_eq!(phases, vec![(1, TouchPhase::End), (2, TouchPhase::Cancel)]);
        assert!(!t.is_game_finger(TouchId(2)));
    }

    #[test]
    fn a_finger_on_the_editors_widgets_stays_the_editors_with_game_fingers_on() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones {
            viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 400.0)),
            playing: true,
            game: true,
            ui: vec![Rect::from_min_max(Pos2::new(300.0, 350.0), Pos2::new(500.0, 400.0))],
            frame: 1,
            ..Default::default()
        };
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(400.0, 380.0))]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(400.0, 380.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{out:?}");
        assert!(t.take_game_events().is_empty());
    }

    #[test]
    fn a_finger_off_the_view_stays_the_editors_with_game_fingers_on() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones { viewport: Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(800.0, 400.0)), playing: true, game: true, frame: 1, ..Default::default() };
        // On the chrome above the view: the usual tap.
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 50.0))]);
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(100.0, 50.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{out:?}");
        assert!(t.take_game_events().is_empty());
    }

    #[test]
    fn losing_focus_lets_go_of_everything() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = play_zones_for_tests();
        let jump = t.zones.jump.unwrap().center();
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, jump)]);
        run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(400.0, 100.0))]);
        let out = run(&mut t, &ctx, vec![Event::WindowFocused(false)]);
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: false, .. })), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::WindowFocused(false))), "{out:?}");
        assert!(!t.any() && t.held.is_empty() && t.pointer.is_none());
    }

    #[test]
    fn playtest_ui_overlay_drag_never_leaks_to_viewport_look_or_game() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones {
            viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 400.0)),
            playing: true,
            game: true,
            ui: vec![Rect::from_min_max(Pos2::new(720.0, 0.0), Pos2::new(800.0, 60.0))],
            frame: 1,
            ..Default::default()
        };
        // Start on a Playtest UI overlay button (e.g. Stop / Fill button), then drag > SLOP into the 3D view.
        let out_start = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(750.0, 30.0))]);
        assert_eq!(t.owner(TouchId(1)), Some(TouchOwner::Ui));
        assert!(!out_start.iter().any(|e| matches!(e, Event::Touch { .. })), "UI touch must not leak raw Event::Touch");
        let out_move = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(650.0, 120.0))]);
        assert_ne!(t.mode(), Some(Mode::Look), "UI touch must never become Mode::Look");
        assert!(!out_move.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, .. })), "{out_move:?}");
        assert!(t.take_game_events().is_empty());
        let _ = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(650.0, 120.0))]);
        assert_eq!(t.owner(TouchId(1)), None);
    }

    #[test]
    fn ribbon_scroll_and_fling_stay_pinned_to_start_and_flag_ui_scroll() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones {
            viewport: Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(800.0, 500.0)),
            playing: false,
            frame: 1,
            ..Default::default()
        };
        let ribbon_start = Pos2::new(300.0, 50.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, ribbon_start)]);
        assert_eq!(t.owner(TouchId(1)), Some(TouchOwner::Ui));
        // Swipe far left and drift down into the 3D viewport (y = 220 > 100).
        std::thread::sleep(Duration::from_millis(10));
        let out_move = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(120.0, 220.0))]);
        assert!(t.is_scroll_from_ui());
        assert!(!out_move.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p != ribbon_start)), "{out_move:?}");
        std::thread::sleep(Duration::from_millis(10));
        let _ = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(40.0, 240.0))]);
        // Fling must also be pinned to ribbon_start, never to the viewport lift position.
        assert!(t.is_scroll_from_ui());
        let out_fling = run(&mut t, &ctx, vec![]);
        assert!(out_fling.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == ribbon_start)), "{out_fling:?}");
        assert!(!out_fling.iter().any(|e| matches!(e, Event::PointerMoved(p) if p.y >= 100.0)), "{out_fling:?}");
    }

    #[test]
    fn fallback_jump_releases_when_game_touch_enables_and_ignores_ui_overlap() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = play_zones_for_tests();
        let jump_pos = t.zones.jump.unwrap().center();
        // When a UI overlay covers the jump zone, tapping there must NOT trigger jump.
        t.zones.ui.push(t.zones.jump.unwrap());
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, jump_pos)]);
        assert!(!t.jumping());
        assert!(!out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, .. })), "{out:?}");
        let _ = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, jump_pos)]);

        // Without UI overlay, jump works, and switching zones.game = true releases Space immediately.
        t.zones.ui.clear();
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, jump_pos)]);
        assert!(t.jumping());
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: true, .. })), "{out:?}");
        t.zones.game = true;
        let out = run(&mut t, &ctx, vec![]);
        assert!(!t.jumping());
        assert!(out.iter().any(|e| matches!(e, Event::Key { key: Key::Space, pressed: false, .. })), "{out:?}");
        assert!(t.held.is_empty());
    }

    #[test]
    fn edit_joystick_wins_over_overlapping_screengui_direct_drag_and_plugin_mouse() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        let joy = Rect::from_min_max(Pos2::new(28.0, 360.0), Pos2::new(140.0, 472.0));
        // ScreenGui element sits directly underneath the virtual joystick.
        let gui_under_joy = Rect::from_min_max(Pos2::new(0.0, 300.0), Pos2::new(220.0, 500.0));
        t.zones = Zones {
            viewport: view,
            playing: false,
            ui: vec![joy],
            direct_drag: vec![gui_under_joy],
            joystick: Some(joy),
            plugin_exclusive_mouse: true,
            frame: 1,
            ..Default::default()
        };
        let start = Pos2::new(84.0, 416.0);
        let out_start = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, start)]);
        assert_eq!(t.owner(TouchId(1)), Some(TouchOwner::EditorJoystick));
        assert!(buttons(&out_start).is_empty(), "{out_start:?}");
        assert!(!out_start.iter().any(|e| matches!(e, Event::PointerMoved(_))), "{out_start:?}");
        // Dragging outside the joystick circle must still never trigger ScreenGui drag or PluginMouse.
        let out_move = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(190.0, 416.0))]);
        assert!(buttons(&out_move).is_empty(), "{out_move:?}");
        assert!(!out_move.iter().any(|e| matches!(e, Event::PointerMoved(_))), "{out_move:?}");
        let out_end = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(190.0, 416.0))]);
        assert!(buttons(&out_end).is_empty(), "{out_end:?}");
    }

    #[test]
    fn plugin_exclusive_mouse_2_finger_cancels_stroke_and_waits_for_all_fingers_up() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        t.zones = Zones {
            viewport: view,
            playing: false,
            plugin_exclusive_mouse: true,
            frame: 1,
            ..Default::default()
        };
        // 1st finger starts painting.
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(300.0, 250.0))]);
        let out_drag = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(340.0, 250.0))]);
        assert_eq!(buttons(&out_drag), vec![(PointerButton::Primary, true)], "{out_drag:?}");
        assert_eq!(t.mode(), Some(Mode::Press));

        // 2nd finger lands -> cancels plugin stroke with a single Button1Up and enters Multi.
        let out_second = run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(500.0, 250.0))]);
        assert_eq!(buttons(&out_second), vec![(PointerButton::Primary, false)], "{out_second:?}");
        assert_eq!(t.mode(), Some(Mode::Multi));

        // Next frame clears hover via PointerGone; moving either finger emits no pointer events.
        let out_multi_move = run(
            &mut t,
            &ctx,
            vec![
                touch(1, TouchPhase::Move, Pos2::new(320.0, 240.0)),
                touch(2, TouchPhase::Move, Pos2::new(520.0, 260.0)),
            ],
        );
        assert!(matches!(out_multi_move.first(), Some(Event::PointerGone)), "{out_multi_move:?}");
        assert!(buttons(&out_multi_move).is_empty(), "{out_multi_move:?}");

        // Lifting 1st finger while 2nd finger is still down must NOT fire Button1Up again
        // and must NOT allow a 3rd finger to start painting before all fingers lift.
        let out_lift1 = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(320.0, 240.0))]);
        assert!(buttons(&out_lift1).is_empty(), "{out_lift1:?}");
        let out_reenter = run(&mut t, &ctx, vec![touch(3, TouchPhase::Start, Pos2::new(360.0, 250.0))]);
        assert!(buttons(&out_reenter).is_empty(), "{out_reenter:?}");
        let out_reenter_move = run(&mut t, &ctx, vec![touch(3, TouchPhase::Move, Pos2::new(410.0, 250.0))]);
        assert!(buttons(&out_reenter_move).is_empty(), "{out_reenter_move:?}");

        // Lift all remaining fingers -> unlocks fresh 1-finger stroke.
        run(
            &mut t,
            &ctx,
            vec![
                touch(2, TouchPhase::End, Pos2::new(520.0, 260.0)),
                touch(3, TouchPhase::End, Pos2::new(410.0, 250.0)),
            ],
        );
        run(&mut t, &ctx, vec![touch(4, TouchPhase::Start, Pos2::new(400.0, 250.0))]);
        let out_fresh = run(&mut t, &ctx, vec![touch(4, TouchPhase::Move, Pos2::new(440.0, 250.0))]);
        assert_eq!(buttons(&out_fresh), vec![(PointerButton::Primary, true)], "{out_fresh:?}");
        let out_fresh_end = run(&mut t, &ctx, vec![touch(4, TouchPhase::End, Pos2::new(440.0, 250.0))]);
        assert_eq!(buttons(&out_fresh_end), vec![(PointerButton::Primary, false)], "{out_fresh_end:?}");
    }

    #[test]
    fn stale_orphaned_pointer_does_not_block_subsequent_button_taps() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        // Touch 1 lands on UI chrome and its End event is lost (orphaned).
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(50.0, 20.0))]);
        assert!(t.any());
        // Age touch 1 past STALE_POINTER_ON_NEW_START.
        t.last_seen.insert(TouchId(1), Instant::now() - STALE_POINTER_ON_NEW_START - Duration::from_millis(50));

        // Touch 2 taps a button on UI chrome -> must reclaim pointer and emit Primary click.
        run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(180.0, 24.0))]);
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::End, Pos2::new(183.0, 26.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{out:?}");
        assert!(!t.any(), "orphaned touch 1 must have been pruned");
    }

    #[test]
    fn touch_cancel_and_timeout_prune_orphaned_touches() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        // Touch 1 leaks on UI chrome.
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(40.0, 20.0))]);
        t.last_seen.insert(TouchId(1), Instant::now() - CANCEL_ORPHAN_AGE - Duration::from_millis(50));
        // Touch 2 starts and is cancelled by Android gesture nav -> prunes both 2 and orphaned 1.
        run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(80.0, 20.0))]);
        run(&mut t, &ctx, vec![touch(2, TouchPhase::Cancel, Pos2::new(80.0, 20.0))]);
        assert!(!t.any());
        assert!(t.pointer.is_none());

        // Touch 3 leaks and sits idle past STALE_TOUCH_TIMEOUT -> pruned on tick().
        run(&mut t, &ctx, vec![touch(3, TouchPhase::Start, Pos2::new(60.0, 20.0))]);
        t.last_seen.insert(TouchId(3), Instant::now() - STALE_TOUCH_TIMEOUT - Duration::from_millis(50));
        let out = run(&mut t, &ctx, vec![]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerGone)), "{out:?}");
        assert!(!t.any());
        assert!(t.pointer.is_none());
    }

    #[test]
    fn ui_button_tap_tolerates_android_finger_jitter_up_to_12pt() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let start = Pos2::new(120.0, 30.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, start)]);
        // 10.5 pt finger roll (previously > 8.0 SLOP turned this into Mode::Scroll and killed the click!).
        let moved = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, start + Vec2::new(10.5, 0.0))]);
        assert!(!moved.iter().any(|e| matches!(e, Event::MouseWheel { .. })), "{moved:?}");
        assert_eq!(t.mode(), Some(Mode::Pending));
        let ended = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, start + Vec2::new(10.5, 0.0))]);
        assert_eq!(buttons(&ended), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{ended:?}");
    }

    #[test]
    fn stale_foreign_touch_expires_after_enabling_touch_layer() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let mut raw = egui::RawInput::default();
        t.set_enabled(false, &mut raw);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(10.0, 10.0))]);
        t.set_enabled(true, &mut raw);
        // Simulate missed End on Start Page finger by aging foreign_last_seen.
        t.foreign_last_seen.insert(TouchId(1), Instant::now() - STALE_FOREIGN_TIMEOUT - Duration::from_millis(50));
        run(&mut t, &ctx, vec![touch(2, TouchPhase::Start, Pos2::new(100.0, 20.0))]);
        let out = run(&mut t, &ctx, vec![touch(2, TouchPhase::End, Pos2::new(100.0, 20.0))]);
        assert_eq!(buttons(&out), vec![(PointerButton::Primary, true), (PointerButton::Primary, false)], "{out:?}");
        assert!(t.foreign.is_empty());
    }

    #[test]
    fn zones_ui_order_background_tap_synthesizes_primary_not_joystick() {
        let ctx = egui::Context::default();
        let panel_rect = Rect::from_min_max(Pos2::new(260.0, 320.0), Pos2::new(760.0, 480.0));
        let tap_pos = Pos2::new(400.0, 400.0);
        // Paint an egui Area at Order::Background so ctx.layer_id_at(tap_pos)
        // explicitly resolves to Order::Background (matching plugin/animator panels).
        let mut full_output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::Area::new(egui::Id::new("bg_panel_test"))
                .order(egui::Order::Background)
                .fixed_pos(panel_rect.min)
                .show(ui.ctx(), |ui| {
                    ui.allocate_exact_size(panel_rect.size(), egui::Sense::click());
                });
        });
        full_output.textures_delta.clear();
        assert_eq!(
            ctx.layer_id_at(tap_pos).map(|l| l.order),
            Some(egui::Order::Background),
            "expected Order::Background layer at tap_pos"
        );

        let mut t = Touch::default();
        t.zones = Zones {
            viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0)),
            playing: false,
            ui: vec![panel_rect],
            joystick: Some(Rect::from_min_max(Pos2::new(28.0, 360.0), Pos2::new(140.0, 472.0))),
            frame: 1,
            ..Default::default()
        };
        let out_start = run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, tap_pos)]);
        assert_eq!(
            t.owner(TouchId(1)),
            Some(TouchOwner::Ui),
            "zones.ui tap on Order::Background must be TouchOwner::Ui, never EditorJoystick"
        );
        assert!(!out_start.iter().any(|e| matches!(e, Event::Touch { .. })), "{out_start:?}");
        let out_end = run(&mut t, &ctx, vec![touch(1, TouchPhase::End, tap_pos)]);
        assert_eq!(
            buttons(&out_end),
            vec![(PointerButton::Primary, true), (PointerButton::Primary, false)],
            "{out_end:?}"
        );
    }

    #[test]
    fn pending_to_press_emits_press_at_start_without_same_frame_move_to_pos() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones {
            viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0)),
            playing: false,
            handle_hover: false,
            frame: 1,
            ..Default::default()
        };
        let start = Pos2::new(200.0, 200.0);
        let moved = Pos2::new(240.0, 200.0);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, start)]);
        assert_eq!(t.mode(), Some(Mode::Pending));

        // Viewport hover-tests p.start and reports handle_hover = true before Move arrives.
        t.zones.handle_hover = true;
        let out = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, moved)]);
        assert_eq!(t.mode(), Some(Mode::Press));
        assert!(
            out.iter().any(|e| matches!(
                e,
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if *pos == start
            )),
            "expected Primary press at p.start: {out:?}"
        );
        assert!(
            out.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == start)),
            "expected PointerMoved(p.start) on press frame: {out:?}"
        );
        assert!(
            !out.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == moved)),
            "must not append PointerMoved(pos) on the Pending -> Press frame: {out:?}"
        );

        // Next move frame drags normally to the live finger position.
        let next_pos = Pos2::new(260.0, 200.0);
        let out_next = run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, next_pos)]);
        assert!(
            out_next.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == next_pos)),
            "expected subsequent drag move: {out_next:?}"
        );
    }
    #[test]
    fn core_gui_scrolling_frame_scrolls_instead_of_camera_look() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.set_enabled(true, &mut egui::RawInput::default());
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        let scroll_list = Rect::from_min_max(Pos2::new(40.0, 60.0), Pos2::new(260.0, 340.0));
        t.zones = Zones {
            viewport: view,
            core_scroll: vec![scroll_list],
            frame: 1,
            ..Default::default()
        };
        let mut raw = egui::RawInput {
            events: vec![Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(91),
                phase: TouchPhase::Start,
                pos: Pos2::new(120.0, 150.0),
                force: None,
            }],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw, 1);
        t.zones.frame = 2;
        let mut raw2 = egui::RawInput {
            events: vec![Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(91),
                phase: TouchPhase::Move,
                pos: Pos2::new(120.0, 200.0),
                force: None,
            }],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw2, 2);
        assert_eq!(t.mode(), Some(Mode::Scroll), "dragging a CoreGui ScrollingFrame must scroll, not orbit camera");
        assert!(
            raw2.events.iter().any(|e| matches!(e, Event::MouseWheel { .. })),
            "expected MouseWheel scroll event for CoreGui ScrollingFrame"
        );
    }

    #[test]
    fn core_gui_direct_drag_emits_primary_instead_of_camera_look() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.set_enabled(true, &mut egui::RawInput::default());
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        let title_bar = Rect::from_min_max(Pos2::new(40.0, 40.0), Pos2::new(360.0, 72.0));
        t.zones = Zones {
            viewport: view,
            direct_drag: vec![title_bar],
            frame: 1,
            ..Default::default()
        };
        let mut raw = egui::RawInput {
            events: vec![Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(92),
                phase: TouchPhase::Start,
                pos: Pos2::new(150.0, 56.0),
                force: None,
            }],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw, 1);
        assert_eq!(t.mode(), Some(Mode::Press), "touching a CoreGui direct-drag control must enter Primary press immediately");
        assert!(
            raw.events.iter().any(|e| matches!(
                e,
                Event::PointerButton { button: PointerButton::Primary, pressed: true, .. }
            )),
            "expected immediate Primary PointerButton press on touch-down for CoreGui direct drag"
        );
        t.zones.frame = 2;
        let mut raw2 = egui::RawInput {
            events: vec![Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: TouchId(92),
                phase: TouchPhase::Move,
                pos: Pos2::new(220.0, 56.0),
                force: None,
            }],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw2, 2);
        assert_eq!(t.mode(), Some(Mode::Press), "dragging a CoreGui title bar/slider must stay in Primary press, not camera look");
    }

    #[test]
    fn starter_gui_selected_direct_drag_emits_primary_and_tracks_move_without_camera_look() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.set_enabled(true, &mut egui::RawInput::default());
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        // Selected StarterGui ImageButton direct_drag region (expanded for handles/lollipop).
        let gui_drag_rect = Rect::from_min_max(Pos2::new(178.0, 134.0), Pos2::new(282.0, 252.0));
        t.zones = Zones {
            viewport: view,
            playing: false,
            direct_drag: vec![gui_drag_rect],
            frame: 1,
            ..Default::default()
        };

        // Frame 1: touch-down on selected GuiObject emits immediate Primary press (no Secondary/Look).
        let start = Pos2::new(230.0, 210.0);
        let mut raw1 = egui::RawInput {
            events: vec![touch(93, TouchPhase::Start, start)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw1, 1);
        assert_eq!(t.mode(), Some(Mode::Press), "touching selected StarterGui direct_drag must enter Primary press");
        assert_eq!(
            buttons(&raw1.events),
            vec![(PointerButton::Primary, true)],
            "expected immediate Primary press on touch-down: {:?}",
            raw1.events
        );
        assert!(
            !raw1.events.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, .. })),
            "must never emit Secondary camera look: {:?}",
            raw1.events
        );

        // Frame 2: dragging across the viewport stays in Mode::Press and emits PointerMoved.
        t.zones.frame = 2;
        t.zones.handle_hover = true;
        let move1 = Pos2::new(295.0, 245.0);
        let mut raw2 = egui::RawInput {
            events: vec![touch(93, TouchPhase::Move, move1)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw2, 2);
        assert_eq!(t.mode(), Some(Mode::Press), "dragging selected StarterGui must stay in Primary press, not camera look");
        assert!(
            raw2.events.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == move1)),
            "expected PointerMoved({move1:?}) while dragging GuiObject: {:?}",
            raw2.events
        );
        assert!(
            !raw2.events.iter().any(|e| matches!(e, Event::PointerButton { button: PointerButton::Secondary, .. })),
            "must never emit Secondary camera look during GuiObject drag: {:?}",
            raw2.events
        );

        // Frame 3: dragging beyond the initial direct_drag rect keeps tracking Primary move.
        t.zones.frame = 3;
        let move2 = Pos2::new(420.0, 310.0);
        let mut raw3 = egui::RawInput {
            events: vec![touch(93, TouchPhase::Move, move2)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw3, 3);
        assert_eq!(t.mode(), Some(Mode::Press));
        assert!(
            raw3.events.iter().any(|e| matches!(e, Event::PointerMoved(p) if *p == move2)),
            "expected PointerMoved({move2:?}) after leaving initial direct_drag rect: {:?}",
            raw3.events
        );

        // Frame 4: lift releases Primary cleanly.
        t.zones.frame = 4;
        let mut raw4 = egui::RawInput {
            events: vec![touch(93, TouchPhase::End, move2)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw4, 4);
        assert_eq!(
            buttons(&raw4.events),
            vec![(PointerButton::Primary, false)],
            "expected Primary release on touch end: {:?}",
            raw4.events
        );
    }

    #[test]
    fn animator_background_drag_orbits_camera_and_two_finger_enters_multi_while_handle_drags_primary() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        t.zones = Zones {
            viewport: view,
            playing: false,
            handle_hover: false,
            plugin_exclusive_mouse: false,
            frame: 1,
            ..Default::default()
        };

        // 1-finger drag in unobstructed viewport (off gizmo handle) enters Mode::Look after deferral.
        let start = Pos2::new(360.0, 240.0);
        let moved = Pos2::new(420.0, 240.0);
        let mut raw1 = egui::RawInput {
            events: vec![touch(101, TouchPhase::Start, start)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw1, 1);
        assert_eq!(t.mode(), Some(Mode::Pending));

        t.zones.frame = 5;
        let mut raw2 = egui::RawInput {
            events: vec![touch(101, TouchPhase::Move, moved)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw2, 5);
        assert_eq!(t.mode(), Some(Mode::Look), "1-finger background drag while animating must enter Mode::Look");
        assert!(
            raw2.events.iter().any(|e| matches!(
                e,
                Event::PointerButton {
                    button: PointerButton::Secondary,
                    pressed: true,
                    ..
                }
            )),
            "expected Secondary button down for camera look: {:?}",
            raw2.events
        );

        // Adding a 2nd finger transitions cleanly into Mode::Multi for pinch/pan.
        t.zones.frame = 4;
        let mut raw3 = egui::RawInput {
            events: vec![touch(102, TouchPhase::Start, Pos2::new(500.0, 240.0))],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw3, 4);
        assert_eq!(t.mode(), Some(Mode::Multi), "2-finger gesture must enter Mode::Multi for pinch/pan");

        // Lift both fingers.
        t.zones.frame = 5;
        let mut raw4 = egui::RawInput {
            events: vec![
                touch(101, TouchPhase::End, moved),
                touch(102, TouchPhase::End, Pos2::new(500.0, 240.0)),
            ],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw4, 5);

        // Touching an actual gizmo handle (handle_hover = true) still enters Mode::Press (Primary drag).
        t.zones.frame = 6;
        let mut raw5 = egui::RawInput {
            events: vec![touch(103, TouchPhase::Start, start)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw5, 6);
        t.zones.handle_hover = true;
        t.zones.frame = 7;
        let mut raw6 = egui::RawInput {
            events: vec![touch(103, TouchPhase::Move, moved)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw6, 7);
        assert_eq!(t.mode(), Some(Mode::Press), "dragging an actual gizmo handle must enter Mode::Press");
    }

    #[test]
    fn orphaned_foreign_touch_is_cleared_on_new_start_and_never_freezes_panel_scroll() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let mut raw = egui::RawInput::default();
        // Start Page (touch layer off): touch 1 starts, then its End is lost during transition.
        t.set_enabled(false, &mut raw);
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(50.0, 50.0))]);
        assert!(t.foreign.contains(&TouchId(1)));
        // Switch to Editor (touch layer on) with orphaned touch 1 still in `foreign`
        // and well within STALE_FOREIGN_TIMEOUT.
        t.set_enabled(true, &mut raw);

        // User starts a brand-new single-finger scroll on Explorer/Properties (touch 2).
        // Must clear orphaned foreign touch 1 immediately and synthesize MouseWheel scroll.
        let out_start = run(
            &mut t,
            &ctx,
            vec![
                touch(2, TouchPhase::Start, Pos2::new(100.0, 200.0)),
                button(Pos2::new(100.0, 200.0), PointerButton::Primary, true),
            ],
        );
        assert!(t.foreign.is_empty(), "orphaned foreign ID must be cleared on fresh Start");
        assert!(buttons(&out_start).is_empty(), "winit synthetic button must be suppressed: {out_start:?}");

        let out_move = run(&mut t, &ctx, vec![touch(2, TouchPhase::Move, Pos2::new(100.0, 245.0))]);
        assert_eq!(t.mode(), Some(Mode::Scroll));
        let wheel_y: f32 = out_move
            .iter()
            .filter_map(|e| match e {
                Event::MouseWheel { delta, .. } => Some(delta.y),
                _ => None,
            })
            .sum();
        assert!((wheel_y - 45.0).abs() < 1e-3, "expected 45pt scroll delta, got {wheel_y}: {out_move:?}");

        // Also verify reused TouchId (same ID as orphaned foreign touch) recovers immediately.
        t.set_enabled(false, &mut raw);
        run(&mut t, &ctx, vec![touch(7, TouchPhase::Start, Pos2::new(20.0, 20.0))]);
        t.set_enabled(true, &mut raw);
        assert!(t.foreign.contains(&TouchId(7)));
        run(&mut t, &ctx, vec![touch(7, TouchPhase::Start, Pos2::new(100.0, 100.0))]);
        assert!(!t.foreign.contains(&TouchId(7)));
        let out_reused = run(&mut t, &ctx, vec![touch(7, TouchPhase::Move, Pos2::new(100.0, 135.0))]);
        assert_eq!(t.mode(), Some(Mode::Scroll), "reused TouchId must scroll normally: {out_reused:?}");
    }

    #[test]
    fn scroll_delta_matches_finger_travel_one_to_one_with_coalesced_moves_and_slow_scroll() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let sum_wheel = |events: &[Event]| -> Vec2 {
            events.iter().fold(Vec2::ZERO, |acc, e| match e {
                Event::MouseWheel { delta, .. } => acc + *delta,
                _ => acc,
            })
        };

        // Start at (100, 200), move with sub-slop steps, coalesced/duplicate moves in one frame,
        // and final End offset -> total MouseWheel sum must match exact finger displacement (1:1).
        let mut total = Vec2::ZERO;
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 200.0))]);
        // Slow initial movement before HOLD, then crossing slop after HOLD must still scroll.
        total += sum_wheel(&run(&mut t, &ctx, vec![touch(1, TouchPhase::Move, Pos2::new(100.0, 206.0))]));
        std::thread::sleep(HOLD + Duration::from_millis(15));
        total += sum_wheel(&run(
            &mut t,
            &ctx,
            vec![
                touch(1, TouchPhase::Move, Pos2::new(100.0, 220.0)),
                touch(1, TouchPhase::Move, Pos2::new(100.0, 220.0)),
                touch(1, TouchPhase::Move, Pos2::new(104.0, 245.0)),
                touch(1, TouchPhase::Move, Pos2::new(112.0, 280.0)),
            ],
        ));
        assert_eq!(t.mode(), Some(Mode::Scroll), "slow scroll moving before HOLD must enter Mode::Scroll, not Mode::Press");
        total += sum_wheel(&run(&mut t, &ctx, vec![touch(1, TouchPhase::End, Pos2::new(115.0, 295.0))]));
        assert!(
            (total.x - 15.0).abs() < 1e-3 && (total.y - 95.0).abs() < 1e-3,
            "expected exact 1:1 scroll delta (15.0, 95.0), got {total:?}"
        );
    }

    #[test]
    fn gizmo_touch_down_defers_across_plugin_tick_frames_and_locks_until_release() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        let view = Rect::from_min_max(Pos2::ZERO, Pos2::new(800.0, 500.0));
        t.zones = Zones {
            viewport: view,
            playing: false,
            handle_hover: false,
            frame: 1,
            ..Default::default()
        };
        let start = Pos2::new(300.0, 250.0);

        // Frame 1: touch lands on a plugin gizmo before plugin_tick sets handle_hover.
        let mut raw1 = egui::RawInput {
            events: vec![touch(50, TouchPhase::Start, start)],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw1, 1);
        assert_eq!(t.mode(), Some(Mode::Pending));

        // Frames 2 & 3: finger moves past SLOP while handle_hover is still false;
        // must stay deferred in Mode::Pending (never falling through to Mode::Look).
        for (frame, x) in [(2u64, 320.0f32), (3u64, 335.0f32)] {
            t.zones.frame = frame;
            let mut raw = egui::RawInput {
                events: vec![touch(50, TouchPhase::Move, Pos2::new(x, 250.0))],
                ..Default::default()
            };
            t.filter(&ctx, &mut raw, frame);
            assert_eq!(t.mode(), Some(Mode::Pending), "frame {frame} must defer for async handle_hover");
            assert!(buttons(&raw.events).is_empty(), "frame {frame} must not emit camera Look: {:?}", raw.events);
        }

        // Frame 4 (within HANDLE_HOVER_DEFER_FRAMES): plugin_tick confirms handle_hover = true.
        // Must lock immediately into Mode::Press (Primary at p.start).
        t.zones.frame = 4;
        t.zones.handle_hover = true;
        let mut raw4 = egui::RawInput {
            events: vec![touch(50, TouchPhase::Move, Pos2::new(350.0, 250.0))],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw4, 4);
        assert_eq!(t.mode(), Some(Mode::Press), "must lock into gizmo drag once handle_hover is confirmed");
        assert_eq!(buttons(&raw4.events), vec![(PointerButton::Primary, true)], "{:?}", raw4.events);

        // Frame 5: even if handle_hover drops to false mid-drag, gizmo drag stays locked until release.
        t.zones.frame = 5;
        t.zones.handle_hover = false;
        let mut raw5 = egui::RawInput {
            events: vec![touch(50, TouchPhase::Move, Pos2::new(410.0, 250.0))],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw5, 5);
        assert_eq!(t.mode(), Some(Mode::Press), "active gizmo drag must stay locked when handle_hover clears");
        assert!(buttons(&raw5.events).is_empty(), "{:?}", raw5.events);

        // Frame 6: release ends the Primary drag cleanly.
        t.zones.frame = 6;
        let mut raw6 = egui::RawInput {
            events: vec![touch(50, TouchPhase::End, Pos2::new(410.0, 250.0))],
            ..Default::default()
        };
        t.filter(&ctx, &mut raw6, 6);
        assert_eq!(buttons(&raw6.events), vec![(PointerButton::Primary, false)], "{:?}", raw6.events);
        assert_eq!(t.mode(), None);
    }

    #[test]
    fn rotation_lock_blocks_view_orbit_and_persists_across_frames_and_restarts() {
        let ctx = egui::Context::default();
        let mut t = Touch::default();
        t.zones = Zones { viewport: Rect::from_min_max(Pos2::ZERO, Pos2::new(500.0, 500.0)), frame: 1, ..Default::default() };
        assert!(!t.rotation_locked());
        assert!(t.toggle_rotation_locked());
        assert!(t.rotation_locked());

        // Fast drag on the 3D view (past HANDLE_HOVER_DEFER_FRAMES) does not start a secondary-button orbit drag or tap on lift.
        run(&mut t, &ctx, vec![touch(1, TouchPhase::Start, Pos2::new(100.0, 100.0))]);
        t.zones.frame = 5;
        let mut raw_m1 = egui::RawInput { events: vec![touch(1, TouchPhase::Move, Pos2::new(140.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_m1, 5);
        assert!(buttons(&raw_m1.events).is_empty(), "{:?}", raw_m1.events);
        assert_ne!(t.mode(), Some(Mode::Look));
        let mut raw_e1 = egui::RawInput { events: vec![touch(1, TouchPhase::End, Pos2::new(140.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_e1, 5);
        assert!(buttons(&raw_e1.events).is_empty(), "{:?}", raw_e1.events);

        // Persists across frame changes, focus loss, disable/re-enable, and gesture restarts.
        t.zones.frame = 6;
        let mut raw = egui::RawInput::default();
        t.set_enabled(false, &mut raw);
        t.set_enabled(true, &mut raw);
        let mut raw_focus = egui::RawInput { events: vec![Event::WindowFocused(false)], ..Default::default() };
        t.filter(&ctx, &mut raw_focus, 6);
        assert!(t.rotation_locked());

        let mut raw_start = egui::RawInput { events: vec![touch(2, TouchPhase::Start, Pos2::new(120.0, 120.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_start, 6);
        t.zones.frame = 10;
        let mut raw_move = egui::RawInput { events: vec![touch(2, TouchPhase::Move, Pos2::new(180.0, 120.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_move, 10);
        assert!(buttons(&raw_move.events).is_empty(), "{:?}", raw_move.events);
        let mut raw_end = egui::RawInput { events: vec![touch(2, TouchPhase::End, Pos2::new(180.0, 120.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_end, 10);

        // Unlocking restores normal right-drag camera orbit after deferral window.
        assert!(!t.toggle_rotation_locked());
        t.zones.frame = 11;
        let mut raw_s = egui::RawInput { events: vec![touch(3, TouchPhase::Start, Pos2::new(100.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_s, 11);
        t.zones.frame = 15;
        let mut raw_m = egui::RawInput { events: vec![touch(3, TouchPhase::Move, Pos2::new(150.0, 100.0))], ..Default::default() };
        t.filter(&ctx, &mut raw_m, 15);
        assert_eq!(buttons(&raw_m.events), vec![(PointerButton::Secondary, true)]);
        assert_eq!(t.mode(), Some(Mode::Look));

        // Locking mid-orbit cleanly releases the secondary button on next tick.
        t.set_rotation_locked(true);
        t.zones.frame = 16;
        let mut raw_tick = egui::RawInput::default();
        t.filter(&ctx, &mut raw_tick, 16);
        assert_eq!(buttons(&raw_tick.events), vec![(PointerButton::Secondary, false)]);
        assert_eq!(t.mode(), Some(Mode::Done));
    }

    #[test]
    fn rotation_lock_preference_round_trips_on_disk() {
        let dir = std::env::temp_dir().join(format!("rostudio_touch_rot_lock_{}", std::process::id()));
        let path = dir.join("touch_rotation_lock");
        let _ = std::fs::remove_dir_all(&dir);

        assert!(!load_rotation_lock_from(&path));

        let mut t1 = Touch::default();
        t1.set_rotation_locked(true);
        t1.save_rotation_lock(&path).unwrap();

        let mut t2 = Touch::default();
        assert!(t2.load_rotation_lock(&path));
        assert!(t2.rotation_locked());

        t2.set_rotation_locked(false);
        t2.save_rotation_lock(&path).unwrap();

        let mut t3 = Touch::default();
        assert!(!t3.load_rotation_lock(&path));
        assert!(!t3.rotation_locked());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
