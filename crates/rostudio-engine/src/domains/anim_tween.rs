//! TweenService stepped natively, as Studio does (Studio,
//! notes in Studio measurements).
//!
//! Studio: TweenService steps (profiler "TweenService") inside the UI
//! layout update (before "UpdateUILayouts"), so a
//! client steps its tweens right after the PreRender handlers with the render
//! frame's dt; a server (no render) steps them after Heartbeat with
//! Heartbeat's dt (probes t_order / studio_t_order_*.txt). The generic
//! stepper `updateGenericTweens`: drops dead entries, moves
//! the tweens Played since the last step into the active list (Studio
//! for each: a newer tween takes over the properties it shares with older
//! ones; an older one left with none is Cancelled), then steps the list
//! from the back (float dt) and swap-removes the ones that
//! finished. So tweens finishing in the same step fire Completed in reverse
//! Play order.
//!
//! Per tween (measured with probes):
//! - Play from Begin / Completed / Cancelled starts over: Delayed while
//!   DelayTime runs (the step that ends the delay writes nothing), then the
//!   start values are read on the first playing step, which already
//!   advances by that step's dt. Play while Playing or Delayed does nothing;
//!   Play while Paused resumes with the elapsed time and start values kept.
//! - A repetition lasts Time (twice with Reverses; the turn carries the
//!   overshoot). Its last step writes the end value; the overshoot is
//!   dropped and the next repetition (after DelayTime again) starts from
//!   the same start values. RepeatCount < 0 repeats forever.
//! - The last step writes the goal and fires Completed(Completed).
//! - Pause only acts while Playing; Cancel while Playing / Delayed / Paused
//!   (state Cancelled, Completed(Cancelled) at the call; values stay).
//! - Destroying the tween or its instance doesn't stop it.
//! - Numbers / vectors / CFrames (position lerp, rotation slerp) / colours /
//!   UDims / Rects interpolate; integer properties round; booleans and
//!   anything else take the goal on the first step.
//! - Easing = TweenService:GetValue (all 33 style × direction rows equal
//!   Studio's to 1e-6, t_ease); Elastic's period is 4/13 (pose easing keeps
//!   its own 0.3, library.luau).

use std::collections::HashMap;

use glam::{Mat3, Quat};
use mlua::{Lua, Value};
use rbx_dom_weak::types::{Ref, Variant};

use crate::runtime::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Begin,
    Delayed,
    Playing,
    Paused,
    Completed,
    Cancelled,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Begin => "Begin",
            State::Delayed => "Delayed",
            State::Playing => "Playing",
            State::Paused => "Paused",
            State::Completed => "Completed",
            State::Cancelled => "Cancelled",
        }
    }
}

pub struct Tween {
    /// The Tween's own Lua value while it is in the active list (keeps it
    /// from being collected, as Studio's list holds it).
    me: Option<Value>,
    inst: Ref,
    inst_val: Value,
    info: Value,
    time: f64,
    style: String,
    dir: String,
    repeats: i32,
    reverses: bool,
    delay: f64,
    goals: Vec<GoalTrack>,
    starts: Option<Vec<Option<(Value, bool)>>>,
    state: State,
    elapsed: f64,
    delay_elapsed: f64,
    rep: i32,
}

struct GoalTrack {
    prop: String,
    target: Value,
    overridden: bool,
}

impl Tween {
    fn reset_goal_overrides(&mut self) {
        for track in &mut self.goals {
            track.overridden = false;
        }
    }

    fn active_prop_names(&self) -> Vec<String> {
        self.goals
            .iter()
            .filter(|track| !track.overridden)
            .map(|track| track.prop.clone())
            .collect()
    }

    /// Marks any still-live tracks whose property appears in `incoming` as overridden.
    /// Returns `true` when this takeover leaves the tween with zero live tracks.
    fn apply_takeover(&mut self, incoming: &[String]) -> bool {
        let mut live_before = 0usize;
        let mut live_after = 0usize;
        for track in &mut self.goals {
            if track.overridden {
                continue;
            }
            live_before += 1;
            if incoming.iter().any(|name| name == &track.prop) {
                track.overridden = true;
            } else {
                live_after += 1;
            }
        }
        live_before > 0 && live_after == 0
    }
}

#[derive(Default)]
pub struct Tweens {
    pub all: rustc_hash::FxHashMap<Ref, Tween>,
    active: Vec<Ref>,
    to_add: Vec<Ref>,
    steps: u64,
}

fn tweens(lua: &Lua) -> mlua::AppDataRefMut<'_, Tweens> {
    if lua.app_data_ref::<Tweens>().is_none() {
        lua.set_app_data(Tweens::default());
    }
    lua.app_data_mut::<Tweens>().expect("tween state")
}

pub fn has_active(lua: &Lua) -> bool {
    lua.app_data_ref::<Tweens>()
        .is_some_and(|t| !t.active.is_empty() || !t.to_add.is_empty())
}

// ------------------------------------------------------------------ easing

fn bounce_out(mut t: f64) -> f64 {
    if t < 1.0 / 2.75 {
        7.5625 * t * t
    } else if t < 2.0 / 2.75 {
        t -= 1.5 / 2.75;
        7.5625 * t * t + 0.75
    } else if t < 2.5 / 2.75 {
        t -= 2.25 / 2.75;
        7.5625 * t * t + 0.9375
    } else {
        t -= 2.625 / 2.75;
        7.5625 * t * t + 0.984375
    }
}

fn ease_in(style: &str, t: f64) -> f64 {
    use std::f64::consts::PI;
    match style {
        "Linear" => t,
        "Sine" => 1.0 - (t * PI / 2.0).cos(),
        "Cubic" => t * t * t,
        "Quart" => t.powi(4),
        "Quint" => t.powi(5),
        "Exponential" => {
            if t == 0.0 {
                0.0
            } else {
                2f64.powf(10.0 * (t - 1.0))
            }
        }
        "Circular" => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
        "Back" => {
            let s = 1.70158;
            t * t * ((s + 1.0) * t - s)
        }
        // Studio's TweenService Elastic: period 4/13 (t_ease: every row
        // matches; the textbook 0.3 is off by up to 0.02).
        "Elastic" => {
            if t == 0.0 || t == 1.0 {
                return t;
            }
            let u = 1.0 - t;
            -(2f64.powf(-10.0 * u)) * ((u - 1.0 / 13.0) * 6.5 * PI).sin()
        }
        "Bounce" => 1.0 - bounce_out(1.0 - t),
        _ => t * t, // Quad
    }
}

/// TweenService:GetValue(alpha, style, direction).
pub fn ease(alpha: f64, style: &str, dir: &str) -> f64 {
    let a = if alpha.is_nan() { 0.0 } else { alpha.clamp(0.0, 1.0) };
    if style == "Linear" {
        return a;
    }
    match dir {
        "In" => ease_in(style, a),
        "InOut" => {
            if a < 0.5 {
                ease_in(style, a * 2.0) / 2.0
            } else {
                1.0 - ease_in(style, (1.0 - a) * 2.0) / 2.0
            }
        }
        _ => 1.0 - ease_in(style, 1.0 - a),
    }
}

// ---------------------------------------------------------- interpolation

fn ud<T: 'static + Clone>(v: &Value) -> Option<T> {
    if let Some(x) = crate::ltypes::vec_any::<T>(v) {
        return Some(x);
    }
    match v {
        Value::UserData(u) => u.borrow::<T>().ok().map(|r| (*r).clone()),
        _ => None,
    }
}

/// start → goal at k (in Lua values). `int`: the property holds an integer.
fn lerp(lua: &Lua, a: &Value, b: &Value, k: f64, int: bool) -> mlua::Result<Value> {
    use mlua::IntoLua;
    let kf = k as f32;
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        let v = x + (y - x) * k;
        return Ok(Value::Number(if int { v.round() } else { v }));
    }
    if let (Some(x), Some(y)) = (crate::ltypes::v3_opt(a), crate::ltypes::v3_opt(b)) {
        return LVector3(x.0.lerp(y.0, kf)).into_lua(lua);
    }
    if let (Some(x), Some(y)) = (ud::<LCFrame>(a), ud::<LCFrame>(b)) {
        return LCFrame(rostudio_core::math::Xform { pos: x.0.pos.lerp(y.0.pos, kf), rot: crate::ltypes::cframe_slerp(&x.0.rot, &y.0.rot, kf) }).into_lua(lua);
    }
    if let (Some(x), Some(y)) = (ud::<LColor3>(a), ud::<LColor3>(b)) {
        return LColor3([0, 1, 2].map(|i| x.0[i] + (y.0[i] - x.0[i]) * kf)).into_lua(lua);
    }
    if let (Some(x), Some(y)) = (ud::<LVector2>(a), ud::<LVector2>(b)) {
        return LVector2(x.0.lerp(y.0, kf)).into_lua(lua);
    }
    let udim = |p: LUDim, q: LUDim| LUDim {
        scale: p.scale + (q.scale - p.scale) * kf,
        offset: (p.offset as f32 + (q.offset - p.offset) as f32 * kf).round() as i32,
    };
    if let (Some(x), Some(y)) = (ud::<LUDim2>(a), ud::<LUDim2>(b)) {
        return LUDim2 { x: udim(x.x, y.x), y: udim(x.y, y.y) }.into_lua(lua);
    }
    if let (Some(x), Some(y)) = (ud::<LUDim>(a), ud::<LUDim>(b)) {
        return udim(x, y).into_lua(lua);
    }
    if let (Some(x), Some(y)) = (ud::<LRect>(a), ud::<LRect>(b)) {
        return LRect { min: x.min.lerp(y.min, kf), max: x.max.lerp(y.max, kf) }.into_lua(lua);
    }
    // Booleans and the rest: the goal from the first step on.
    Ok(if k > 0.0 { b.clone() } else { a.clone() })
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

// ------------------------------------------------------------------ API

fn enum_name(v: &Value, dflt: &str) -> String {
    ud::<LEnumItem>(v).map(|e| e.name).unwrap_or_else(|| dflt.to_string())
}

fn state_value(lua: &Lua, s: State) -> mlua::Result<Value> {
    match LEnumItem::from_name("PlaybackState", s.name()) {
        Some(e) => crate::ltypes::enum_value(lua, e),
        None => Ok(Value::Nil),
    }
}

fn notify_playback_state(lua: &Lua, tween_ref: Ref) -> mlua::Result<()> {
    let needs_signal = {
        let w = world(lua)?;
        w.listening.contains(&tween_ref) || w.item_changed || rostudio_core::telemetry::on()
    };
    if !needs_signal {
        return Ok(());
    }
    let prop_name = Value::String(lua.create_string("PlaybackState")?);
    {
        let mut w = world(lua)?;
        w.fire(tween_ref, "Changed", vec![prop_name]);
        w.fire(tween_ref, "Changed:PlaybackState", vec![]);
    }
    signal_timing::flush_immediate(lua);
    Ok(())
}

fn completed(lua: &Lua, tw: Ref, s: State) -> mlua::Result<()> {
    let v = state_value(lua, s)?;
    world(lua)?.fire(tw, "Completed", vec![v]);
    signal_timing::flush_immediate(lua);
    Ok(())
}

fn collect_validated_goals(lua: &Lua, target: Ref, table: &mlua::Table) -> mlua::Result<Vec<GoalTrack>> {
    let mut tracks = Vec::new();
    for entry in table.pairs::<Value, Value>() {
        let (key_val, goal_val) = entry?;
        if let Value::String(prop_str) = key_val {
            let prop = prop_str.to_str()?.to_string();
            if index(lua, target, &prop).is_err() {
                return Err(rt_err(format!("TweenService:Create no property named '{prop}' for object")));
            }
            tracks.push(GoalTrack {
                prop,
                target: goal_val,
                overridden: false,
            });
        }
    }
    Ok(tracks)
}

/// TweenService:Create: a Tween instance, registered here.
fn create(lua: &Lua, (inst, info, goals): (Value, Value, Value)) -> mlua::Result<Value> {
    let target = opt_inst(&inst).ok_or_else(|| rt_err("TweenService:Create: Unable to cast value to Object"))?;
    let tween_info = ud::<LTweenInfo>(&info).ok_or_else(|| rt_err("Unable to cast value to TweenInfo"))?;
    let Value::Table(goal_table) = goals else {
        return Err(rt_err("TweenService:Create: property table expected"));
    };
    let tracks = collect_validated_goals(lua, target, &goal_table)?;
    let r = super::super::super::ext::create_any(lua, "Tween")?;
    tweens(lua).all.insert(
        r,
        Tween {
            me: None,
            inst: target,
            inst_val: inst,
            info,
            time: tween_info.time,
            style: tween_info.easing_style.name.clone(),
            dir: tween_info.easing_direction.name.clone(),
            repeats: tween_info.repeat_count,
            reverses: tween_info.reverses,
            delay: tween_info.delay_time,
            goals: tracks,
            starts: None,
            state: State::Begin,
            elapsed: 0.0,
            delay_elapsed: 0.0,
            rep: 0,
        },
    );
    inst_value(lua, r)
}

fn play(lua: &Lua, me: Value) -> mlua::Result<bool> {
    let Some(r) = opt_inst(&me) else { return Ok(false) };
    let transitioned = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        let before = tw.state;
        match before {
            State::Playing | State::Delayed => return Ok(true),
            State::Paused => tw.state = State::Playing,
            State::Begin | State::Completed | State::Cancelled => {
                tw.elapsed = 0.0;
                tw.delay_elapsed = 0.0;
                tw.rep = 0;
                tw.starts = None;
                tw.reset_goal_overrides();
                tw.state = if tw.delay > 0.0 { State::Delayed } else { State::Playing };
            }
        }
        tw.me = Some(me);
        let changed = tw.state != before;
        if !t.active.contains(&r) && !t.to_add.contains(&r) {
            t.to_add.push(r);
        }
        changed
    };
    if transitioned {
        notify_playback_state(lua, r)?;
    }
    Ok(true)
}

fn pause(lua: &Lua, me: Value) -> mlua::Result<bool> {
    let Some(r) = opt_inst(&me) else { return Ok(false) };
    let transitioned = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        if tw.state == State::Playing {
            tw.state = State::Paused;
            true
        } else {
            false
        }
    };
    if transitioned {
        notify_playback_state(lua, r)?;
    }
    Ok(true)
}

fn cancel(lua: &Lua, me: Value) -> mlua::Result<bool> {
    let Some(r) = opt_inst(&me) else { return Ok(false) };
    let cancelled = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        if matches!(tw.state, State::Playing | State::Delayed | State::Paused) {
            tw.state = State::Cancelled;
            tw.elapsed = 0.0;
            true
        } else {
            false
        }
    };
    if cancelled {
        notify_playback_state(lua, r)?;
        completed(lua, r, State::Cancelled)?;
    }
    Ok(true)
}

/// Tween.PlaybackState / Instance / TweenInfo (runtime_ext asks through
/// the `__rs_tween_get` global).
fn get(lua: &Lua, (me, key): (Value, String)) -> mlua::Result<Value> {
    let Some(r) = opt_inst(&me) else { return Ok(Value::Nil) };
    let (state, inst, info) = {
        let t = tweens(lua);
        match t.all.get(&r) {
            Some(tw) => (tw.state, tw.inst_val.clone(), tw.info.clone()),
            None => (State::Begin, Value::Nil, Value::Nil),
        }
    };
    match key.as_str() {
        "PlaybackState" => state_value(lua, state),
        "Instance" => Ok(inst),
        "TweenInfo" => {
            if matches!(info, Value::Nil) {
                let f: mlua::Function = lua.globals().get::<mlua::Table>("TweenInfo")?.get("new")?;
                f.call(())
            } else {
                Ok(info)
            }
        }
        _ => Ok(Value::Nil),
    }
}

pub fn install(lua: &Lua) -> mlua::Result<()> {
    let g = lua.globals();
    g.set("__rs_tween_create", lua.create_function(create)?)?;
    g.set("__rs_tween_play", lua.create_function(play)?)?;
    g.set("__rs_tween_pause", lua.create_function(pause)?)?;
    g.set("__rs_tween_cancel", lua.create_function(cancel)?)?;
    g.set("__rs_tween_get", lua.create_function(get)?)?;
    g.set(
        "__rs_tween_ease",
        lua.create_function(|_, (a, s, d): (f64, Value, Value)| {
            Ok(ease(a, &enum_name(&s, "Quad"), &enum_name(&d, "Out")))
        })?,
    )?;
    Ok(())
}

// ------------------------------------------------------------------ step

/// The property's current value, and whether it holds an integer.
fn read(lua: &Lua, inst: Ref, key: &str) -> Option<(Value, bool)> {
    let v = index(lua, inst, key).ok()?;
    let int = world(lua).ok().is_some_and(|w| {
        matches!(w.d().prop(inst, key), Some(Variant::Int32(_) | Variant::Int64(_)))
    });
    Some((v, int))
}

fn write(lua: &Lua, inst: Ref, key: &str, v: Value) {
    if newindex(lua, inst, key, v).is_ok() {
        signal_timing::flush_immediate(lua);
    }
}

enum StepPrep {
    Inactive,
    DelayWait,
    DelayFinished,
    CaptureStarts(Ref, Vec<String>),
    Ready,
}

enum RepTransition {
    Inactive,
    StayDelayed,
    NextImmediate,
    NextDelayed,
    Finished,
}

/// One tween's step; false once it leaves the active list.
fn step_one(lua: &Lua, r: Ref, dt: f64) -> mlua::Result<bool> {
    let prep = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        match tw.state {
            State::Delayed => {
                tw.delay_elapsed += dt;
                if tw.delay_elapsed >= tw.delay {
                    tw.state = State::Playing;
                    tw.elapsed = 0.0;
                    StepPrep::DelayFinished
                } else {
                    StepPrep::DelayWait
                }
            }
            State::Playing => match tw.starts {
                None => StepPrep::CaptureStarts(
                    tw.inst,
                    tw.goals.iter().map(|track| track.prop.clone()).collect(),
                ),
                Some(_) => StepPrep::Ready,
            },
            _ => StepPrep::Inactive,
        }
    };
    match prep {
        StepPrep::Inactive => return Ok(false),
        StepPrep::DelayWait => return Ok(true),
        StepPrep::DelayFinished => {
            notify_playback_state(lua, r)?;
            return Ok(true);
        }
        StepPrep::CaptureStarts(inst, prop_names) => {
            let captured: Vec<Option<(Value, bool)>> = prop_names.iter().map(|p| read(lua, inst, p)).collect();
            if let Some(tw) = tweens(lua).all.get_mut(&r) {
                tw.starts = Some(captured);
            }
        }
        StepPrep::Ready => {}
    }

    let (inst, writes, k, rep_end) = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        if tw.state != State::Playing {
            return Ok(false);
        }
        tw.elapsed += dt;
        let period = tw.time * if tw.reverses { 2.0 } else { 1.0 };
        let rep_end = tw.elapsed >= period || tw.time <= 0.0;
        let k = if rep_end {
            if tw.reverses { 0.0 } else { 1.0 }
        } else {
            let alpha = if tw.elapsed < tw.time { tw.elapsed / tw.time } else { (period - tw.elapsed) / tw.time };
            ease(alpha, &tw.style, &tw.dir)
        };
        let starts = tw.starts.clone().unwrap_or_default();
        let writes: Vec<(String, Value, Value, bool)> = tw
            .goals
            .iter()
            .zip(starts)
            .filter_map(|(track, start)| {
                if track.overridden {
                    return None;
                }
                start.map(|(sv, is_int)| (track.prop.clone(), sv, track.target.clone(), is_int))
            })
            .collect();
        (tw.inst, writes, k, rep_end)
    };
    for (key, a, b, int) in writes {
        let v = if rep_end && !int {
            if k == 1.0 { b } else { a }
        } else {
            lerp(lua, &a, &b, k, int)?
        };
        write(lua, inst, &key, v);
    }
    if !rep_end {
        return Ok(true);
    }
    // Advance repetition state after property writes so Changed callbacks still observe Playing.
    let outcome = {
        let mut t = tweens(lua);
        let Some(tw) = t.all.get_mut(&r) else { return Ok(false) };
        if tw.state != State::Playing {
            if tw.state == State::Delayed {
                RepTransition::StayDelayed
            } else {
                RepTransition::Inactive
            }
        } else {
            tw.rep += 1;
            if tw.repeats >= 0 && tw.rep > tw.repeats {
                tw.state = State::Completed;
                tw.me = None;
                RepTransition::Finished
            } else {
                tw.elapsed = 0.0;
                if tw.delay > 0.0 {
                    tw.state = State::Delayed;
                    tw.delay_elapsed = 0.0;
                    RepTransition::NextDelayed
                } else {
                    RepTransition::NextImmediate
                }
            }
        }
    };
    match outcome {
        RepTransition::Inactive => Ok(false),
        RepTransition::StayDelayed | RepTransition::NextImmediate => Ok(true),
        RepTransition::NextDelayed => {
            notify_playback_state(lua, r)?;
            Ok(true)
        }
        RepTransition::Finished => {
            notify_playback_state(lua, r)?;
            completed(lua, r, State::Completed)?;
            Ok(false)
        }
    }
}

/// The frame's tween step (frame hook `\0tween`): Studio's
/// updateGenericTweens.
pub fn step(lua: &Lua, dt: f64) -> mlua::Result<()> {
    let adding = {
        let mut t = tweens(lua);
        t.steps += 1;
        // Tween instances the collector freed (not playing, unreferenced).
        if t.steps % 120 == 0 && !t.all.is_empty() {
            let w = world(lua)?;
            let d = w.d();
            t.all.retain(|r, tw| tw.me.is_some() || d.dom.get_by_ref(*r).is_some());
        }
        if t.active.is_empty() && t.to_add.is_empty() {
            return Ok(());
        }
        std::mem::take(&mut t.to_add)
    };
    // Newly started tweens take over overlapping properties on the same target instance.
    let mut by_inst: Option<rustc_hash::FxHashMap<Ref, Vec<Ref>>> = None;
    for r in adding {
        let superseded: Vec<Ref> = {
            let mut t = tweens(lua);
            let Some(incoming) = t.all.get(&r) else { continue };
            if !matches!(incoming.state, State::Playing | State::Delayed) {
                continue;
            }
            let target_inst = incoming.inst;
            let claimed_props = incoming.active_prop_names();
            let index_map = by_inst.get_or_insert_with(|| {
                let mut grouped: rustc_hash::FxHashMap<Ref, Vec<Ref>> = Default::default();
                for &active_ref in &t.active {
                    if let Some(tw) = t.all.get(&active_ref) {
                        grouped.entry(tw.inst).or_default().push(active_ref);
                    }
                }
                grouped
            });
            let peers: Vec<Ref> = index_map.get(&target_inst).cloned().unwrap_or_default();
            let mut cancelled_peers = Vec::new();
            for peer_ref in peers {
                if peer_ref == r {
                    continue;
                }
                let Some(peer) = t.all.get_mut(&peer_ref) else { continue };
                if peer.inst != target_inst || !matches!(peer.state, State::Playing | State::Delayed) {
                    continue;
                }
                if peer.apply_takeover(&claimed_props) {
                    peer.state = State::Cancelled;
                    peer.me = None;
                    cancelled_peers.push(peer_ref);
                }
            }
            t.active.push(r);
            index_map.entry(target_inst).or_default().push(r);
            cancelled_peers
        };
        for peer_ref in superseded {
            notify_playback_state(lua, peer_ref)?;
            completed(lua, peer_ref, State::Cancelled)?;
        }
    }
    // Back to front; a finished tween's slot takes the last one.
    let mut i = tweens(lua).active.len();
    while i > 0 {
        i -= 1;
        let r = match tweens(lua).active.get(i) {
            Some(r) => *r,
            None => continue,
        };
        if !step_one(lua, r, dt)? {
            let mut t = tweens(lua);
            if i < t.active.len() && t.active[i] == r {
                t.active.swap_remove(i);
            } else if let Some(j) = t.active.iter().position(|x| *x == r) {
                t.active.swap_remove(j);
            }
            if let Some(tw) = t.all.get_mut(&r) {
                if tw.state != State::Paused {
                    tw.me = None;
                }
                // A paused tween keeps its Lua value until resumed or freed.
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rbx_dom_weak::InstanceBuilder;
    use rostudio_core::doc::Document;

    use crate::runtime::{RunMode, Runtime, World};

    fn exec_tween_script(script_src: &str, ticks: usize) {
        let mut doc = Document::new_place();
        let root = doc.dom.root_ref();
        let run_service = doc
            .find_child(root, "RunService")
            .unwrap_or_else(|| doc.dom.insert(root, InstanceBuilder::new("RunService")));
        let server_scripts = doc.find_child(root, "ServerScriptService").unwrap();
        let script_ref = doc.dom.insert(
            server_scripts,
            InstanceBuilder::new("Script")
                .with_name("TweenHarness")
                .with_property("Source", script_src.to_string()),
        );
        let rt = Runtime::new().unwrap();
        rt.enter(World::new(doc, RunMode::Run));
        rt.bind_globals().unwrap();
        rt.run_script(script_ref);
        let dt = 1.0 / 60.0;
        for _ in 0..ticks {
            rt.fire(run_service, "Heartbeat", vec![mlua::Value::Number(dt)]);
            rt.step(dt);
        }
        let logs = rt.leave().output;
        assert!(
            logs.iter().any(|(_, line)| line.contains("ok-tween")),
            "missing ok-tween marker in output: {logs:?}"
        );
    }

    #[test]
    fn playback_state_signals_cover_full_lifecycle() {
        exec_tween_script(
            r#"
            local TweenService = game:GetService("TweenService")
            local block = Instance.new("Part")
            block.Parent = workspace

            local history = {}
            local propEvents = {}
            local info = TweenInfo.new(0.05, Enum.EasingStyle.Linear, Enum.EasingDirection.Out, 0, false, 0.03)
            local main = TweenService:Create(block, info, { Transparency = 1 })
            main:GetPropertyChangedSignal("PlaybackState"):Connect(function()
                table.insert(history, main.PlaybackState.Name)
            end)
            main.Changed:Connect(function(prop)
                table.insert(propEvents, prop)
            end)

            main:Play()
            assert(main.PlaybackState == Enum.PlaybackState.Delayed)
            task.wait(0.05)
            assert(main.PlaybackState == Enum.PlaybackState.Playing)
            main:Pause()
            assert(main.PlaybackState == Enum.PlaybackState.Paused)
            main:Play()
            assert(main.PlaybackState == Enum.PlaybackState.Playing)
            task.wait(0.1)
            assert(main.PlaybackState == Enum.PlaybackState.Completed)
            assert(table.concat(history, "->") == "Delayed->Playing->Paused->Playing->Completed")
            assert(#propEvents == 5 and propEvents[1] == "PlaybackState")

            local cancelLog = {}
            local manual = TweenService:Create(block, TweenInfo.new(1), { Transparency = 0 })
            manual:GetPropertyChangedSignal("PlaybackState"):Connect(function()
                table.insert(cancelLog, manual.PlaybackState.Name)
            end)
            manual:Play()
            manual:Cancel()
            assert(table.concat(cancelLog, "->") == "Playing->Cancelled")

            local overriddenLog = {}
            local first = TweenService:Create(block, TweenInfo.new(1), { Transparency = 0.2 })
            first:GetPropertyChangedSignal("PlaybackState"):Connect(function()
                table.insert(overriddenLog, first.PlaybackState.Name)
            end)
            first:Play()
            task.wait(0.02)
            local second = TweenService:Create(block, TweenInfo.new(1), { Transparency = 0.8 })
            second:Play()
            task.wait(0.02)
            assert(table.concat(overriddenLog, "->") == "Playing->Cancelled")
            second:Cancel()
            print("ok-tween")
            "#,
            30,
        );
    }

    #[test]
    fn create_rejects_bad_info_and_unknown_properties() {
        exec_tween_script(
            r#"
            local TweenService = game:GetService("TweenService")
            local block = Instance.new("Part")
            block.Parent = workspace

            local okNil, errNil = pcall(function()
                TweenService:Create(block, nil, { Transparency = 1 })
            end)
            assert(not okNil and string.find(tostring(errNil), "Unable to cast value to TweenInfo", 1, true))

            local okTbl, errTbl = pcall(function()
                TweenService:Create(block, { Time = 1 }, { Transparency = 1 })
            end)
            assert(not okTbl and string.find(tostring(errTbl), "Unable to cast value to TweenInfo", 1, true))

            local okProp, _ = pcall(function()
                TweenService:Create(block, TweenInfo.new(0.25), { NotARealField = 42 })
            end)
            assert(not okProp)

            local okGood, created = pcall(function()
                return TweenService:Create(block, TweenInfo.new(0.25), { Transparency = 0.4 })
            end)
            assert(okGood and created ~= nil)
            print("ok-tween")
            "#,
            5,
        );
    }
}
