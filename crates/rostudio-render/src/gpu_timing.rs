//! ROSTUDIO_GPU_TIMING=1: GPU time per pass group, from timestamp queries.
//!
//! `begin(device, encoder)` writes a timestamp; each `mark(encoder, label)`
//! writes another and books the GPU time since the previous one to `label`.
//! `end_frame` resolves completed query slots into readback buffers strictly on
//! the calling (drawing) thread—deferring OpenGL resolves by 3 frames to avoid
//! CPU/GPU stalls and GL context-lock errors—and harvests finished frames.
//! `take()` returns accumulated per-label milliseconds and per-frame totals.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use egui_wgpu::wgpu;

const MAX_QUERIES: u32 = 256;
const BASE_RING_SLOTS: usize = 4;
/// Number of frames to defer timestamp query resolution on OpenGL backends so
/// `glGetQueryObject` never stalls the drawing thread or races the GL context.
const GL_DEFER_FRAMES: u64 = 3;

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlotPhase {
    Idle = 0,
    PendingResolve = 1,
    Mapping = 2,
    Ready = 3,
    Failed = 4,
}

impl SlotPhase {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::PendingResolve,
            2 => Self::Mapping,
            3 => Self::Ready,
            4 => Self::Failed,
            _ => Self::Idle,
        }
    }
}

fn benchmark_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ROSTUDIO_GPU_TIMING").is_some())
}

static AUTOMATIC: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_automatic(enabled: bool) {
    AUTOMATIC.store(enabled, Ordering::Relaxed);
}

fn on() -> bool {
    benchmark_enabled() || AUTOMATIC.load(Ordering::Relaxed) || rostudio_core::profiler::gpu_wanted()
}

/// Every labelled span is timed (the bench or the profiler wants them), not
/// only the scene span automatic quality reads.
fn detailed() -> bool {
    benchmark_enabled() || rostudio_core::profiler::gpu_wanted()
}

/// Keep timestamp queries available if Automatic is selected after startup.
pub fn features(adapter: wgpu::Features) -> wgpu::Features {
    adapter & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
}

pub fn last_scene_ms() -> Option<f32> {
    if !on() {
        return None;
    }
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()?
        .last_scene_ms
        .take()
}

struct QuerySlot {
    query_set: wgpu::QuerySet,
    resolve_buf: wgpu::Buffer,
    readback_buf: wgpu::Buffer,
    spans: Vec<(u32, u32, &'static str)>,
    scene_span: Option<(u32, u32)>,
    count: u32,
    phase: Arc<AtomicU8>,
    /// Profiler timestamp when the frame's work was submitted.
    submit_cpu_ns: u64,
    /// Frame index at which this slot transitioned to `PendingResolve`.
    recorded_frame: u64,
}

impl QuerySlot {
    fn new(device: &wgpu::Device) -> Self {
        let byte_size = u64::from(MAX_QUERIES) * 8;
        Self {
            query_set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("gpu timing"),
                ty: wgpu::QueryType::Timestamp,
                count: MAX_QUERIES,
            }),
            resolve_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu timing resolve"),
                size: byte_size,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback_buf: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu timing read"),
                size: byte_size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            spans: Vec::new(),
            scene_span: None,
            count: 0,
            phase: Arc::new(AtomicU8::new(SlotPhase::Idle as u8)),
            submit_cpu_ns: 0,
            recorded_frame: 0,
        }
    }

    fn phase(&self) -> SlotPhase {
        SlotPhase::from_u8(self.phase.load(Ordering::Acquire))
    }

    fn set_phase(&self, next: SlotPhase) {
        self.phase.store(next as u8, Ordering::Release);
    }

    fn clear_metadata(&mut self) {
        self.count = 0;
        self.spans.clear();
        self.scene_span = None;
    }

    fn byte_len(&self) -> u64 {
        u64::from(self.count) * 8
    }

    fn is_due_for_resolve(&self, current_frame: u64, defer_frames: u64) -> bool {
        self.phase() == SlotPhase::PendingResolve
            && current_frame.saturating_sub(self.recorded_frame) >= defer_frames
    }
}

struct TimingState {
    slots: Vec<QuerySlot>,
    active_slot: Option<usize>,
    prev_query: Option<u32>,
    encoder_first_query: Option<u32>,
    period_ns: f64,
    results: Vec<(&'static str, f64)>,
    totals: Vec<f64>,
    last_scene_ms: Option<f32>,
    frame_counter: u64,
    defer_frames: u64,
}

impl TimingState {
    fn write_timestamp(&mut self, encoder: &mut wgpu::CommandEncoder) -> Option<u32> {
        let slot = self.slots.get_mut(self.active_slot?)?;
        if slot.count >= MAX_QUERIES {
            return None;
        }
        let idx = slot.count;
        encoder.write_timestamp(&slot.query_set, idx);
        slot.count += 1;
        Some(idx)
    }

    fn retire_active_slot(&mut self, frame: u64) {
        let Some(idx) = self.active_slot else { return };
        let slot = &mut self.slots[idx];
        if slot.count > 0 && !slot.spans.is_empty() {
            slot.submit_cpu_ns = rostudio_core::profiler::now_ns();
            slot.recorded_frame = frame;
            slot.set_phase(SlotPhase::PendingResolve);
        } else {
            slot.clear_metadata();
        }
    }

    /// Resolves any slots whose deferral window has elapsed. Must run on the
    /// drawing thread so OpenGL query resolution never contends on the GL context.
    fn resolve_due_slots(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: u64) {
        let due_indices: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.is_due_for_resolve(frame, self.defer_frames).then_some(i))
            .collect();
        if due_indices.is_empty() {
            return;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gpu timing"),
        });
        for &idx in &due_indices {
            let slot = &self.slots[idx];
            encoder.resolve_query_set(&slot.query_set, 0..slot.count, &slot.resolve_buf, 0);
            encoder.copy_buffer_to_buffer(
                &slot.resolve_buf,
                0,
                &slot.readback_buf,
                0,
                slot.byte_len(),
            );
        }
        queue.submit([encoder.finish()]);

        for idx in due_indices {
            let slot = &self.slots[idx];
            slot.set_phase(SlotPhase::Mapping);
            let phase_flag = Arc::clone(&slot.phase);
            slot.readback_buf
                .slice(..slot.byte_len())
                .map_async(wgpu::MapMode::Read, move |res| {
                    let next = if res.is_ok() {
                        SlotPhase::Ready
                    } else {
                        SlotPhase::Failed
                    };
                    phase_flag.store(next as u8, Ordering::Release);
                });
        }
    }

    fn harvest_ready_slots(&mut self) {
        let period = self.period_ns;
        let bench_on = benchmark_enabled();
        let profiler_on = rostudio_core::profiler::active();
        for slot in &mut self.slots {
            match slot.phase() {
                SlotPhase::Failed => {
                    slot.clear_metadata();
                    slot.set_phase(SlotPhase::Idle);
                }
                SlotPhase::Ready => {
                    if let Ok(mapped) = slot.readback_buf.slice(..slot.byte_len()).get_mapped_range()
                    {
                        let timestamps: Vec<u64> = mapped
                            .chunks_exact(8)
                            .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap_or([0; 8])))
                            .collect();
                        if profiler_on {
                            emit_profiler_spans(slot, &timestamps, period);
                        }
                        let mut frame_total_ms = 0.0;
                        for &(start_q, end_q, label) in &slot.spans {
                            let ms = timestamps[end_q as usize]
                                .wrapping_sub(timestamps[start_q as usize])
                                as f64
                                * period
                                / 1e6;
                            if !(0.0..1000.0).contains(&ms) {
                                continue;
                            }
                            frame_total_ms += ms;
                            if bench_on {
                                match self.results.iter_mut().find(|entry| entry.0 == label) {
                                    Some(entry) => entry.1 += ms,
                                    None => self.results.push((label, ms)),
                                }
                            }
                        }
                        if let Some((start_q, end_q)) = slot.scene_span {
                            let scene_ms = timestamps[end_q as usize]
                                .wrapping_sub(timestamps[start_q as usize])
                                as f64
                                * period
                                / 1e6;
                            if scene_ms > 0.0 && scene_ms < 1000.0 {
                                self.last_scene_ms = Some(scene_ms as f32);
                            }
                        }
                        if bench_on {
                            self.totals.push(frame_total_ms);
                        }
                    }
                    slot.readback_buf.unmap();
                    slot.clear_metadata();
                    slot.set_phase(SlotPhase::Idle);
                }
                _ => {}
            }
        }
    }
}

static STATE: Mutex<Option<TimingState>> = Mutex::new(None);
static UNSUPPORTED: OnceLock<()> = OnceLock::new();

fn init(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<TimingState> {
    let required =
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    if !device.features().contains(required) {
        UNSUPPORTED.get_or_init(|| {
            eprintln!("ROSTUDIO_GPU_TIMING: the adapter has no timestamp queries inside encoders")
        });
        return None;
    }
    rostudio_core::bench::set_gpu_timing(take);

    let is_gl = device.adapter_info().backend == wgpu::Backend::Gl;
    let defer_frames = if is_gl { GL_DEFER_FRAMES } else { 0 };
    let ring_len = BASE_RING_SLOTS + defer_frames as usize;
    let slots = (0..ring_len).map(|_| QuerySlot::new(device)).collect();

    Some(TimingState {
        slots,
        active_slot: Some(0),
        prev_query: None,
        encoder_first_query: None,
        period_ns: queue.get_timestamp_period() as f64,
        results: Vec::new(),
        totals: Vec::new(),
        last_scene_ms: None,
        frame_counter: 0,
        defer_frames,
    })
}

/// Starts a timed run of work in `encoder` (each encoder that is timed).
pub fn begin(device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder) {
    if !on() || UNSUPPORTED.get().is_some() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = init(device, queue);
    }
    let Some(st) = guard.as_mut() else { return };
    st.prev_query = st.write_timestamp(encoder);
    st.encoder_first_query = st.prev_query;
}

/// Books the GPU time since the last `begin` / `mark` in this encoder to `label`.
pub fn mark(encoder: &mut wgpu::CommandEncoder, label: &'static str) {
    if !on() || (!detailed() && label != "gpu: post") {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = guard.as_mut() else { return };
    let Some(prev) = st.prev_query else { return };
    let Some(curr) = st.write_timestamp(encoder) else { return };
    let active_idx = st.active_slot.unwrap_or(0);
    let slot = &mut st.slots[active_idx];
    slot.spans.push((prev, curr, label));
    if label == "gpu: post" {
        slot.scene_span = st.encoder_first_query.map(|start| (start, curr));
    }
    st.prev_query = Some(curr);
}

/// Called once per frame on the drawing thread after frame commands are submitted.
/// Retires the current slot, resolves any slots whose deferral window has passed
/// (3 frames on OpenGL, immediate on other backends), polls without blocking, and
/// harvests completed readbacks.
pub fn end_frame(device: &wgpu::Device, queue: &wgpu::Queue) {
    if !on() {
        return;
    }
    let _scope = rostudio_core::bench::scope("gpu_timing_end_frame");
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = guard.as_mut() else { return };

    let current_frame = st.frame_counter;
    st.frame_counter = st.frame_counter.wrapping_add(1);

    st.retire_active_slot(current_frame);
    st.resolve_due_slots(device, queue, current_frame);
    st.prev_query = None;
    st.encoder_first_query = None;

    let _ = device.poll(wgpu::PollType::Poll);
    st.harvest_ready_slots();

    st.active_slot = st
        .slots
        .iter()
        .position(|slot| slot.phase() == SlotPhase::Idle && slot.count == 0);
}

/// Hands a finished frame's spans to the profiler's GPU lane.
fn emit_profiler_spans(slot: &QuerySlot, timestamps: &[u64], period: f64) {
    use rostudio_core::profiler::{frame_at, lane_span, Cat, FrameKind};
    let Some(base_ts) = slot.spans.iter().map(|&(a, _, _)| timestamps[a as usize]).min() else {
        return;
    };
    let to_ns = |ts: u64| slot.submit_cpu_ns + (ts.wrapping_sub(base_ts) as f64 * period) as u64;
    frame_at(FrameKind::Gpu, slot.submit_cpu_ns);
    let mut ordered: Vec<_> = slot
        .spans
        .iter()
        .filter(|&&(a, b, _)| timestamps[b as usize] >= timestamps[a as usize])
        .collect();
    ordered.sort_by_key(|&&(_, b, _)| timestamps[b as usize]);
    for &&(a, b, label) in &ordered {
        let start_ns = to_ns(timestamps[a as usize]);
        let end_ns = to_ns(timestamps[b as usize]);
        if end_ns.saturating_sub(start_ns) < 1_000_000_000 {
            lane_span("GPU", label, Cat::Gpu, start_ns, end_ns);
        }
    }
}

/// The GPU milliseconds per label since the last call, and each finished
/// frame's total.
pub fn take() -> (Vec<(&'static str, f64)>, Vec<f64>) {
    if !on() {
        return (Vec::new(), Vec::new());
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(st) => (std::mem::take(&mut st.results), std::mem::take(&mut st.totals)),
        None => (Vec::new(), Vec::new()),
    }
}

/// `queue.submit(bufs)`, timed as `label` (a timestamp before and after,
/// in their own command buffers) with the switch on. Doesn't disturb a
/// `begin`/`mark` run being recorded in another encoder meanwhile.
pub fn submit(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &'static str,
    bufs: impl IntoIterator<Item = wgpu::CommandBuffer>,
) {
    if !detailed() || UNSUPPORTED.get().is_some() {
        queue.submit(bufs);
        return;
    }
    let saved = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| (s.prev_query, s.encoder_first_query));
    let mut before = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gpu timing"),
    });
    begin(device, queue, &mut before);
    let mut after = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gpu timing"),
    });
    mark(&mut after, label);
    if let Some(st) = STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        (st.prev_query, st.encoder_first_query) = saved.unwrap_or_default();
    }
    queue.submit(
        std::iter::once(before.finish())
            .chain(bufs)
            .chain(std::iter::once(after.finish())),
    );
}
