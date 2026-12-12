//! Clean-room bounded PCM ring-buffer streaming APIs for `AudioStreamWriter` and
//! `AudioStreamReader`, with wire-linked fan-out via `AudioStreamRegistry`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rbx_dom_weak::types::{Ref, Variant};
use rostudio_core::doc::Document;

/// Default PCM sample rate in Hz.
pub const DEFAULT_SAMPLING_RATE: u32 = 48_000;
/// Minimum supported PCM sample rate in Hz.
pub const MIN_SAMPLING_RATE: u32 = 8_000;
/// Maximum supported PCM sample rate in Hz.
pub const MAX_SAMPLING_RATE: u32 = 192_000;

/// Default channel count (mono).
pub const DEFAULT_CHANNEL_COUNT: u8 = 1;
/// Minimum supported channel count (mono).
pub const MIN_CHANNEL_COUNT: u8 = 1;
/// Maximum supported channel count (stereo).
pub const MAX_CHANNEL_COUNT: u8 = 2;

/// Default ring-buffer capacity in samples per channel (1 second at 48 kHz).
pub const DEFAULT_BUFFER_SIZE: usize = 48_000;
/// Upper bound on samples per channel to prevent unbounded allocations.
pub const MAX_BUFFER_SIZE: usize = 48_000 * 60;

/// Sanitizes a single PCM sample: non-finite values (`NaN`, `±inf`) become `0.0`,
/// and finite values are clamped to `[-1.0, 1.0]`.
#[inline]
pub fn sanitize_sample(sample: f32) -> f32 {
    if !sample.is_finite() {
        0.0
    } else {
        sample.clamp(-1.0, 1.0)
    }
}

/// Configuration for a PCM audio stream buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStreamConfig {
    /// Sample rate in Hz (default `48_000`).
    pub sampling_rate: u32,
    /// Interleaved channel count in `1..=2` (default `1`).
    pub channel_count: u8,
    /// Capacity in samples per channel (default `48_000`).
    pub buffer_size: usize,
}

impl Default for AudioStreamConfig {
    fn default() -> Self {
        Self {
            sampling_rate: DEFAULT_SAMPLING_RATE,
            channel_count: DEFAULT_CHANNEL_COUNT,
            buffer_size: DEFAULT_BUFFER_SIZE,
        }
    }
}

impl AudioStreamConfig {
    /// Creates a sanitized stream configuration, clamping out-of-range parameters
    /// to safe bounds.
    pub fn new(sampling_rate: u32, channel_count: u8, buffer_size: usize) -> Self {
        let rate = if sampling_rate == 0 {
            DEFAULT_SAMPLING_RATE
        } else {
            sampling_rate.clamp(MIN_SAMPLING_RATE, MAX_SAMPLING_RATE)
        };
        let channels = channel_count.clamp(MIN_CHANNEL_COUNT, MAX_CHANNEL_COUNT);
        let size = if buffer_size == 0 {
            DEFAULT_BUFFER_SIZE
        } else {
            buffer_size.clamp(1, MAX_BUFFER_SIZE)
        };
        Self {
            sampling_rate: rate,
            channel_count: channels,
            buffer_size: size,
        }
    }

    /// Total interleaved `f32` sample capacity (`buffer_size * channel_count`).
    #[inline]
    pub fn total_capacity(&self) -> usize {
        self.buffer_size
            .saturating_mul(self.channel_count as usize)
            .max(1)
    }
}

/// Bounded FIFO ring buffer storing sanitized interleaved `f32` PCM samples.
///
/// On overflow, the oldest unread samples are dropped cleanly so live audio
/// streams never stall or panic.
#[derive(Debug, Clone)]
pub struct AudioStreamBuffer {
    config: AudioStreamConfig,
    data: Vec<f32>,
    head: usize,
    len: usize,
    dropped_samples: u64,
}

impl Default for AudioStreamBuffer {
    fn default() -> Self {
        Self::new(AudioStreamConfig::default())
    }
}

impl AudioStreamBuffer {
    /// Allocates a bounded ring buffer with the given sanitized configuration.
    pub fn new(config: AudioStreamConfig) -> Self {
        let sanitized = AudioStreamConfig::new(
            config.sampling_rate,
            config.channel_count,
            config.buffer_size,
        );
        let cap = sanitized.total_capacity();
        Self {
            config: sanitized,
            data: vec![0.0; cap],
            head: 0,
            len: 0,
            dropped_samples: 0,
        }
    }

    /// Returns the active stream configuration.
    #[inline]
    pub fn config(&self) -> AudioStreamConfig {
        self.config
    }

    /// Returns the configured sample rate in Hz.
    #[inline]
    pub fn sampling_rate(&self) -> u32 {
        self.config.sampling_rate
    }

    /// Returns the configured channel count (`1` or `2`).
    #[inline]
    pub fn channel_count(&self) -> u8 {
        self.config.channel_count
    }

    /// Returns the configured capacity in samples per channel.
    #[inline]
    pub fn buffer_size(&self) -> usize {
        self.config.buffer_size
    }

    /// Returns total interleaved sample capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.data.len()
    }

    /// Returns the number of unread interleaved samples currently buffered.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no unread samples are buffered.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` when the ring buffer is at capacity.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.len == self.data.len()
    }

    /// Returns the number of additional samples that can be written without
    /// dropping older samples.
    #[inline]
    pub fn available_space(&self) -> usize {
        self.data.len().saturating_sub(self.len)
    }

    /// Total count of samples dropped due to ring-buffer overflow.
    #[inline]
    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples
    }

    /// Writes `samples` into the ring buffer, sanitizing non-finite values to
    /// `0.0` and clamping finite values to `[-1.0, 1.0]`.
    ///
    /// If writing would exceed capacity, the oldest buffered samples are dropped
    /// cleanly to retain the newest PCM data. Returns the number of input samples
    /// processed.
    pub fn write(&mut self, samples: &[f32]) -> usize {
        if samples.is_empty() {
            return 0;
        }
        let cap = self.data.len();
        if samples.len() >= cap {
            let overflow = self.len.saturating_add(samples.len() - cap);
            self.dropped_samples = self.dropped_samples.saturating_add(overflow as u64);
            let start = samples.len() - cap;
            for (dst, &src) in self.data.iter_mut().zip(&samples[start..]) {
                *dst = sanitize_sample(src);
            }
            self.head = 0;
            self.len = cap;
            return samples.len();
        }

        let overflow = (self.len + samples.len()).saturating_sub(cap);
        if overflow > 0 {
            self.head = (self.head + overflow) % cap;
            self.len -= overflow;
            self.dropped_samples = self.dropped_samples.saturating_add(overflow as u64);
        }

        for &src in samples {
            let tail = (self.head + self.len) % cap;
            self.data[tail] = sanitize_sample(src);
            self.len += 1;
        }
        samples.len()
    }

    /// Copies up to `count` oldest unread samples without consuming them.
    pub fn peek(&self, count: usize) -> Vec<f32> {
        let n = count.min(self.len);
        if n == 0 {
            return Vec::new();
        }
        let cap = self.data.len();
        let mut out = Vec::with_capacity(n);
        let first = n.min(cap - self.head);
        out.extend_from_slice(&self.data[self.head..self.head + first]);
        if first < n {
            out.extend_from_slice(&self.data[..n - first]);
        }
        out
    }

    /// Reads and consumes up to `count` oldest unread samples in FIFO order.
    pub fn read(&mut self, count: usize) -> Vec<f32> {
        let out = self.peek(count);
        let n = out.len();
        if n > 0 {
            self.head = (self.head + n) % self.data.len();
            self.len -= n;
        }
        out
    }

    /// Drops all currently buffered samples.
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Reconfigures the buffer, reallocating storage and clearing buffered data.
    pub fn reconfigure(&mut self, config: AudioStreamConfig) {
        let sanitized = AudioStreamConfig::new(
            config.sampling_rate,
            config.channel_count,
            config.buffer_size,
        );
        self.config = sanitized;
        self.data = vec![0.0; sanitized.total_capacity()];
        self.head = 0;
        self.len = 0;
    }
}

#[inline]
fn lock_buffer(buf: &Arc<Mutex<AudioStreamBuffer>>) -> MutexGuard<'_, AudioStreamBuffer> {
    buf.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Lock-safe PCM stream reader backed by a bounded `AudioStreamBuffer`.
#[derive(Debug, Clone)]
pub struct AudioStreamReader {
    buffer: Arc<Mutex<AudioStreamBuffer>>,
}

impl Default for AudioStreamReader {
    fn default() -> Self {
        Self::new(AudioStreamConfig::default())
    }
}

impl AudioStreamReader {
    /// Creates a new reader with the given stream configuration.
    pub fn new(config: AudioStreamConfig) -> Self {
        Self {
            buffer: Arc::new(Mutex::new(AudioStreamBuffer::new(config))),
        }
    }

    /// Wraps an existing shared `AudioStreamBuffer`.
    pub fn from_shared_buffer(buffer: Arc<Mutex<AudioStreamBuffer>>) -> Self {
        Self { buffer }
    }

    /// Returns a cloned handle to the underlying shared buffer.
    pub fn shared_buffer(&self) -> Arc<Mutex<AudioStreamBuffer>> {
        Arc::clone(&self.buffer)
    }

    /// Returns the reader's active configuration.
    pub fn config(&self) -> AudioStreamConfig {
        lock_buffer(&self.buffer).config()
    }

    /// Returns the configured sample rate in Hz.
    pub fn sampling_rate(&self) -> u32 {
        lock_buffer(&self.buffer).sampling_rate()
    }

    /// Returns the configured channel count (`1` or `2`).
    pub fn channel_count(&self) -> u8 {
        lock_buffer(&self.buffer).channel_count()
    }

    /// Returns the configured capacity in samples per channel.
    pub fn buffer_size(&self) -> usize {
        lock_buffer(&self.buffer).buffer_size()
    }

    /// Returns total interleaved sample capacity.
    pub fn capacity(&self) -> usize {
        lock_buffer(&self.buffer).capacity()
    }

    /// Returns the number of unread interleaved samples currently available.
    pub fn samples_available(&self) -> usize {
        lock_buffer(&self.buffer).len()
    }

    /// Returns the number of samples dropped due to overflow.
    pub fn dropped_samples(&self) -> u64 {
        lock_buffer(&self.buffer).dropped_samples()
    }

    /// Reads and consumes up to `count` samples in FIFO order.
    pub fn read(&mut self, count: usize) -> Vec<f32> {
        lock_buffer(&self.buffer).read(count)
    }

    /// Copies up to `count` oldest unread samples without advancing the read cursor.
    pub fn peek(&self, count: usize) -> Vec<f32> {
        lock_buffer(&self.buffer).peek(count)
    }

    /// Clears all buffered samples in this reader.
    pub fn clear(&mut self) {
        lock_buffer(&self.buffer).clear();
    }

    /// Reconfigures the reader's ring buffer and clears pending samples.
    pub fn reconfigure(&mut self, config: AudioStreamConfig) {
        lock_buffer(&self.buffer).reconfigure(config);
    }
}

/// Lock-safe PCM stream writer with optional fan-out to linked `AudioStreamReader`s.
#[derive(Debug, Clone)]
pub struct AudioStreamWriter {
    buffer: Arc<Mutex<AudioStreamBuffer>>,
    linked_readers: Arc<Mutex<Vec<Arc<Mutex<AudioStreamBuffer>>>>>,
}

impl Default for AudioStreamWriter {
    fn default() -> Self {
        Self::new(AudioStreamConfig::default())
    }
}

impl AudioStreamWriter {
    /// Creates a new writer with the given stream configuration.
    pub fn new(config: AudioStreamConfig) -> Self {
        Self {
            buffer: Arc::new(Mutex::new(AudioStreamBuffer::new(config))),
            linked_readers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns the writer's active configuration.
    pub fn config(&self) -> AudioStreamConfig {
        lock_buffer(&self.buffer).config()
    }

    /// Returns the configured sample rate in Hz.
    pub fn sampling_rate(&self) -> u32 {
        lock_buffer(&self.buffer).sampling_rate()
    }

    /// Returns the configured channel count (`1` or `2`).
    pub fn channel_count(&self) -> u8 {
        lock_buffer(&self.buffer).channel_count()
    }

    /// Returns the configured capacity in samples per channel.
    pub fn buffer_size(&self) -> usize {
        lock_buffer(&self.buffer).buffer_size()
    }

    /// Returns total interleaved sample capacity.
    pub fn capacity(&self) -> usize {
        lock_buffer(&self.buffer).capacity()
    }

    /// Returns the remaining free sample slots in the writer's local ring buffer.
    pub fn available_space(&self) -> usize {
        lock_buffer(&self.buffer).available_space()
    }

    /// Returns the number of samples currently held in the writer's local ring buffer.
    pub fn samples_buffered(&self) -> usize {
        lock_buffer(&self.buffer).len()
    }

    /// Returns the number of samples dropped by the writer's local ring buffer.
    pub fn dropped_samples(&self) -> u64 {
        lock_buffer(&self.buffer).dropped_samples()
    }

    /// Writes `samples` into the writer's ring buffer and fans them out to all
    /// linked readers. Non-finite samples are sanitized to `0.0` and finite
    /// values are clamped to `[-1.0, 1.0]`.
    pub fn write(&mut self, samples: &[f32]) -> usize {
        if samples.is_empty() {
            return 0;
        }
        let written = {
            let mut buf = lock_buffer(&self.buffer);
            buf.write(samples)
        };
        let targets: Vec<Arc<Mutex<AudioStreamBuffer>>> = {
            let links = self
                .linked_readers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            links.clone()
        };
        for target in targets {
            let mut rbuf = lock_buffer(&target);
            rbuf.write(samples);
        }
        written
    }

    /// Flushes (clears) the writer's local staging buffer, restoring full
    /// `available_space()` without discarding samples already delivered to
    /// linked readers.
    pub fn flush(&mut self) {
        lock_buffer(&self.buffer).clear();
    }

    /// Connects a reader so future writes fan out into its buffer.
    /// Returns `true` if the reader was newly linked, or `false` if already linked.
    pub fn link_reader(&mut self, reader: &AudioStreamReader) -> bool {
        let target = reader.shared_buffer();
        let mut links = self
            .linked_readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if links.iter().any(|existing| Arc::ptr_eq(existing, &target)) {
            return false;
        }
        links.push(target);
        true
    }

    /// Disconnects a previously linked reader. Returns `true` if it was present.
    pub fn unlink_reader(&mut self, reader: &AudioStreamReader) -> bool {
        let target = reader.shared_buffer();
        let mut links = self
            .linked_readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let before = links.len();
        links.retain(|existing| !Arc::ptr_eq(existing, &target));
        links.len() != before
    }

    /// Returns the number of currently linked readers.
    pub fn linked_reader_count(&self) -> usize {
        self.linked_readers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    /// Reconfigures the writer's local ring buffer and clears its buffered data.
    pub fn reconfigure(&mut self, config: AudioStreamConfig) {
        lock_buffer(&self.buffer).reconfigure(config);
    }
}

/// Identifier for a registered `AudioStreamWriter` or `AudioStreamReader`,
/// supporting both DOM `Ref` handles and standalone numeric channel IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamId {
    Ref(Ref),
    Channel(u64),
}

impl From<Ref> for StreamId {
    fn from(r: Ref) -> Self {
        Self::Ref(r)
    }
}

impl From<u64> for StreamId {
    fn from(channel: u64) -> Self {
        Self::Channel(channel)
    }
}

/// Registry managing `AudioStreamWriter`s, `AudioStreamReader`s, and the
/// wire-links connecting writers to zero or more readers.
#[derive(Debug, Default)]
pub struct AudioStreamRegistry {
    writers: HashMap<StreamId, AudioStreamWriter>,
    readers: HashMap<StreamId, AudioStreamReader>,
    links: HashMap<StreamId, Vec<StreamId>>,
}

impl AudioStreamRegistry {
    /// Creates an empty audio stream registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers (or replaces) an `AudioStreamWriter` under `id`.
    pub fn register_writer(
        &mut self,
        id: impl Into<StreamId>,
        config: AudioStreamConfig,
    ) -> &mut AudioStreamWriter {
        let id = id.into();
        let mut writer = AudioStreamWriter::new(config);
        if let Some(reader_ids) = self.links.get(&id) {
            for rid in reader_ids {
                if let Some(reader) = self.readers.get(rid) {
                    writer.link_reader(reader);
                }
            }
        }
        self.writers.insert(id, writer);
        self.writers.get_mut(&id).expect("writer just inserted")
    }

    /// Registers (or replaces) an `AudioStreamReader` under `id`.
    pub fn register_reader(
        &mut self,
        id: impl Into<StreamId>,
        config: AudioStreamConfig,
    ) -> &mut AudioStreamReader {
        let id = id.into();
        let old_reader = self.readers.insert(id, AudioStreamReader::new(config));
        let new_reader = self.readers.get(&id).expect("reader just inserted").clone();
        for (writer_id, targets) in &self.links {
            if targets.contains(&id) {
                if let Some(writer) = self.writers.get_mut(writer_id) {
                    if let Some(ref prev) = old_reader {
                        writer.unlink_reader(prev);
                    }
                    writer.link_reader(&new_reader);
                }
            }
        }
        self.readers.get_mut(&id).expect("reader exists")
    }

    /// Unregisters a writer or reader and removes any wire links referencing it.
    pub fn unregister(&mut self, id: impl Into<StreamId>) {
        let id = id.into();
        self.writers.remove(&id);
        self.links.remove(&id);
        if let Some(removed_reader) = self.readers.remove(&id) {
            for (writer_id, targets) in &mut self.links {
                let before = targets.len();
                targets.retain(|&rid| rid != id);
                if targets.len() != before {
                    if let Some(writer) = self.writers.get_mut(writer_id) {
                        writer.unlink_reader(&removed_reader);
                    }
                }
            }
        }
    }

    /// Looks up a registered writer by ID.
    pub fn writer(&self, id: impl Into<StreamId>) -> Option<&AudioStreamWriter> {
        self.writers.get(&id.into())
    }

    /// Looks up a registered writer mutably by ID.
    pub fn writer_mut(&mut self, id: impl Into<StreamId>) -> Option<&mut AudioStreamWriter> {
        self.writers.get_mut(&id.into())
    }

    /// Looks up a registered reader by ID.
    pub fn reader(&self, id: impl Into<StreamId>) -> Option<&AudioStreamReader> {
        self.readers.get(&id.into())
    }

    /// Looks up a registered reader mutably by ID.
    pub fn reader_mut(&mut self, id: impl Into<StreamId>) -> Option<&mut AudioStreamReader> {
        self.readers.get_mut(&id.into())
    }

    /// Wire-links a registered writer to a registered reader so writes fan out
    /// to the reader. Returns `true` if both endpoints exist (idempotent).
    pub fn link(&mut self, writer_id: impl Into<StreamId>, reader_id: impl Into<StreamId>) -> bool {
        let writer_id = writer_id.into();
        let reader_id = reader_id.into();
        let Some(reader) = self.readers.get(&reader_id).cloned() else {
            return false;
        };
        let Some(writer) = self.writers.get_mut(&writer_id) else {
            return false;
        };
        writer.link_reader(&reader);
        let entry = self.links.entry(writer_id).or_default();
        if !entry.contains(&reader_id) {
            entry.push(reader_id);
        }
        true
    }

    /// Removes the wire-link between a writer and a reader.
    pub fn unlink(
        &mut self,
        writer_id: impl Into<StreamId>,
        reader_id: impl Into<StreamId>,
    ) -> bool {
        let writer_id = writer_id.into();
        let reader_id = reader_id.into();
        let mut removed = false;
        if let Some(targets) = self.links.get_mut(&writer_id) {
            let before = targets.len();
            targets.retain(|&rid| rid != reader_id);
            removed = targets.len() != before;
        }
        if let (Some(writer), Some(reader)) =
            (self.writers.get_mut(&writer_id), self.readers.get(&reader_id))
        {
            removed |= writer.unlink_reader(reader);
        }
        removed
    }

    /// Lists all reader IDs currently linked to `writer_id`.
    pub fn linked_readers(&self, writer_id: impl Into<StreamId>) -> Vec<StreamId> {
        self.links
            .get(&writer_id.into())
            .cloned()
            .unwrap_or_default()
    }

    /// Writes PCM samples to a registered writer, fanning out to all linked readers.
    pub fn write(&mut self, writer_id: impl Into<StreamId>, samples: &[f32]) -> usize {
        self.writers
            .get_mut(&writer_id.into())
            .map_or(0, |w| w.write(samples))
    }

    /// Flushes a registered writer's local buffer.
    pub fn flush(&mut self, writer_id: impl Into<StreamId>) -> bool {
        if let Some(w) = self.writers.get_mut(&writer_id.into()) {
            w.flush();
            true
        } else {
            false
        }
    }

    /// Returns available space in a registered writer's local buffer.
    pub fn available_space(&self, writer_id: impl Into<StreamId>) -> usize {
        self.writers
            .get(&writer_id.into())
            .map_or(0, AudioStreamWriter::available_space)
    }

    /// Reads up to `count` samples from a registered reader.
    pub fn read(&mut self, reader_id: impl Into<StreamId>, count: usize) -> Vec<f32> {
        self.readers
            .get_mut(&reader_id.into())
            .map_or_else(Vec::new, |r| r.read(count))
    }

    /// Peeks up to `count` samples from a registered reader without consuming them.
    pub fn peek(&self, reader_id: impl Into<StreamId>, count: usize) -> Vec<f32> {
        self.readers
            .get(&reader_id.into())
            .map_or_else(Vec::new, |r| r.peek(count))
    }

    /// Returns the number of unread samples available in a registered reader.
    pub fn samples_available(&self, reader_id: impl Into<StreamId>) -> usize {
        self.readers
            .get(&reader_id.into())
            .map_or(0, AudioStreamReader::samples_available)
    }

    /// Clears all buffered samples in a registered reader.
    pub fn clear_reader(&mut self, reader_id: impl Into<StreamId>) -> bool {
        if let Some(r) = self.readers.get_mut(&reader_id.into()) {
            r.clear();
            true
        } else {
            false
        }
    }

    /// Synchronizes `AudioStreamWriter`, `AudioStreamReader`, and `Wire` instances
    /// from a `Document` into this registry so DOM-wired streams route cleanly.
    pub fn sync_wires_from_document(&mut self, doc: &Document) {
        let mut wires: Vec<(Ref, Ref)> = Vec::new();
        let mut stack = vec![doc.dom.root_ref()];
        while let Some(r) = stack.pop() {
            if let Some(inst) = doc.dom.get_by_ref(r) {
                match inst.class.as_str() {
                    "AudioStreamWriter" => {
                        let id = StreamId::Ref(r);
                        let cfg = config_from_document(doc, r);
                        if !self.writers.contains_key(&id) {
                            self.register_writer(id, cfg);
                        }
                    }
                    "AudioStreamReader" => {
                        let id = StreamId::Ref(r);
                        let cfg = config_from_document(doc, r);
                        if !self.readers.contains_key(&id) {
                            self.register_reader(id, cfg);
                        }
                    }
                    "Wire" => {
                        let src = match doc.prop(r, "SourceInstance") {
                            Some(Variant::Ref(s)) if s.is_some() => Some(s),
                            _ => None,
                        };
                        let dst = match doc.prop(r, "TargetInstance") {
                            Some(Variant::Ref(t)) if t.is_some() => Some(t),
                            _ => None,
                        };
                        if let (Some(src), Some(dst)) = (src, dst) {
                            wires.push((src, dst));
                        }
                    }
                    _ => {}
                }
                for &child in inst.children() {
                    stack.push(child);
                }
            }
        }
        for (src, dst) in wires {
            self.link(StreamId::Ref(src), StreamId::Ref(dst));
        }
    }
}

fn int_prop(doc: &Document, r: Ref, key: &str, default: i64) -> i64 {
    match doc.prop(r, key) {
        Some(Variant::Int32(v)) => v as i64,
        Some(Variant::Int64(v)) => v,
        Some(Variant::Float32(v)) if v.is_finite() => v as i64,
        Some(Variant::Float64(v)) if v.is_finite() => v as i64,
        _ => default,
    }
}

fn config_from_document(doc: &Document, r: Ref) -> AudioStreamConfig {
    let rate = int_prop(doc, r, "SamplingRate", DEFAULT_SAMPLING_RATE as i64).max(0) as u32;
    let channels = int_prop(doc, r, "ChannelCount", DEFAULT_CHANNEL_COUNT as i64)
        .clamp(0, u8::MAX as i64) as u8;
    let size = int_prop(doc, r, "BufferSize", DEFAULT_BUFFER_SIZE as i64).max(0) as usize;
    AudioStreamConfig::new(rate, channels, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbx_dom_weak::InstanceBuilder;

    #[test]
    fn default_config_and_parameter_bounds() {
        let def = AudioStreamConfig::default();
        assert_eq!(def.sampling_rate, 48_000);
        assert_eq!(def.channel_count, 1);
        assert_eq!(def.buffer_size, 48_000);
        assert_eq!(def.total_capacity(), 48_000);

        let clamped = AudioStreamConfig::new(0, 8, 128);
        assert_eq!(clamped.sampling_rate, 48_000);
        assert_eq!(clamped.channel_count, 2);
        assert_eq!(clamped.buffer_size, 128);
        assert_eq!(clamped.total_capacity(), 256);

        let low = AudioStreamConfig::new(100, 0, 0);
        assert_eq!(low.sampling_rate, MIN_SAMPLING_RATE);
        assert_eq!(low.channel_count, 1);
        assert_eq!(low.buffer_size, DEFAULT_BUFFER_SIZE);
    }

    #[test]
    fn ring_buffer_wrap_around_fifo_order() {
        let cfg = AudioStreamConfig::new(48_000, 1, 5);
        let mut buf = AudioStreamBuffer::new(cfg);

        assert_eq!(buf.write(&[0.1, 0.2, 0.3, 0.4]), 4);
        assert_eq!(buf.len(), 4);
        assert_eq!(buf.available_space(), 1);

        // Consume 3 samples so head advances to index 3.
        assert_eq!(buf.peek(2), vec![0.1, 0.2]);
        assert_eq!(buf.len(), 4);
        assert_eq!(buf.read(3), vec![0.1, 0.2, 0.3]);
        assert_eq!(buf.len(), 1);

        // Write 4 more samples wrapping around index 5 -> 0, 1, 2.
        assert_eq!(buf.write(&[0.5, 0.6, 0.7, 0.8]), 4);
        assert!(buf.is_full());
        assert_eq!(buf.available_space(), 0);
        assert_eq!(buf.dropped_samples(), 0);

        // Peek and read across the wrap-around boundary.
        assert_eq!(buf.peek(5), vec![0.4, 0.5, 0.6, 0.7, 0.8]);
        assert_eq!(buf.read(2), vec![0.4, 0.5]);
        assert_eq!(buf.read(10), vec![0.6, 0.7, 0.8]);
        assert!(buf.is_empty());
        assert_eq!(buf.read(4), Vec::<f32>::new());
    }

    #[test]
    fn nan_inf_sanitization_and_amplitude_clamping() {
        let cfg = AudioStreamConfig::new(48_000, 1, 16);
        let mut writer = AudioStreamWriter::new(cfg);
        let mut reader = AudioStreamReader::new(cfg);
        assert!(writer.link_reader(&reader));

        let input = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            2.5,
            -3.75,
            1.0,
            -1.0,
            0.25,
            -0.5,
            0.0,
        ];
        assert_eq!(writer.write(&input), input.len());

        let out = reader.read(input.len());
        assert_eq!(
            out,
            vec![0.0, 0.0, 0.0, 1.0, -1.0, 1.0, -1.0, 0.25, -0.5, 0.0]
        );
        assert!(out.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
    }

    #[test]
    fn overflow_capacity_handling_and_flush_clear() {
        let cfg = AudioStreamConfig::new(48_000, 1, 4);
        let mut writer = AudioStreamWriter::new(cfg);
        let mut reader = AudioStreamReader::new(cfg);
        writer.link_reader(&reader);

        // Incremental overflow: capacity 4, write 3 then 3 -> oldest 2 dropped.
        assert_eq!(writer.write(&[0.1, 0.2, 0.3]), 3);
        assert_eq!(writer.available_space(), 1);
        assert_eq!(writer.write(&[0.4, 0.5, 0.6]), 3);
        assert_eq!(writer.available_space(), 0);
        assert_eq!(writer.dropped_samples(), 2);
        assert_eq!(reader.dropped_samples(), 2);
        assert_eq!(reader.samples_available(), 4);
        assert_eq!(reader.peek(4), vec![0.3, 0.4, 0.5, 0.6]);

        // Writer flush restores writer space without erasing unread reader data.
        writer.flush();
        assert_eq!(writer.available_space(), 4);
        assert_eq!(writer.samples_buffered(), 0);
        assert_eq!(reader.samples_available(), 4);

        // Single-burst write larger than capacity keeps newest 4 samples cleanly.
        assert_eq!(writer.write(&[-0.9, -0.8, -0.7, -0.6, -0.5, -0.4]), 6);
        assert_eq!(reader.read(4), vec![-0.7, -0.6, -0.5, -0.4]);
        assert_eq!(reader.samples_available(), 0);

        // Reader clear drops pending samples cleanly.
        writer.write(&[0.2, 0.4]);
        assert_eq!(reader.samples_available(), 2);
        reader.clear();
        assert_eq!(reader.samples_available(), 0);
        assert_eq!(reader.read(2), Vec::<f32>::new());
    }

    #[test]
    fn linked_writer_to_reader_fan_out_transfer() {
        let cfg = AudioStreamConfig::new(48_000, 2, 8); // stereo: 16 interleaved samples
        let mut registry = AudioStreamRegistry::new();

        registry.register_writer(1u64, cfg);
        registry.register_reader(10u64, cfg);
        registry.register_reader(20u64, cfg);

        assert!(registry.link(1u64, 10u64));
        assert!(registry.link(1u64, 20u64));
        // Duplicate link is idempotent.
        assert!(registry.link(1u64, 10u64));
        assert_eq!(registry.linked_readers(1u64).len(), 2);

        let stereo_frame = [0.25, -0.25, 0.5, -0.5];
        assert_eq!(registry.write(1u64, &stereo_frame), 4);
        assert_eq!(registry.samples_available(10u64), 4);
        assert_eq!(registry.samples_available(20u64), 4);

        // Readers maintain independent read cursors.
        assert_eq!(registry.read(10u64, 2), vec![0.25, -0.25]);
        assert_eq!(registry.samples_available(10u64), 2);
        assert_eq!(registry.samples_available(20u64), 4);
        assert_eq!(registry.read(20u64, 4), vec![0.25, -0.25, 0.5, -0.5]);

        // Unlinking stops further fan-out to that reader only.
        assert!(registry.unlink(1u64, 20u64));
        assert_eq!(registry.write(1u64, &[0.75, -0.75]), 2);
        assert_eq!(registry.read(10u64, 4), vec![0.5, -0.5, 0.75, -0.75]);
        assert_eq!(registry.samples_available(20u64), 0);

        // Unregistering cleans up links cleanly.
        registry.unregister(10u64);
        assert!(registry.linked_readers(1u64).is_empty());
        assert_eq!(registry.samples_available(10u64), 0);
    }

    #[test]
    fn sync_wires_from_document_and_default_properties() {
        let mut doc = Document::new_place();
        let root = doc.dom.root_ref();
        let writer_ref = doc
            .dom
            .insert(root, InstanceBuilder::new("AudioStreamWriter"));
        let reader_ref = doc
            .dom
            .insert(root, InstanceBuilder::new("AudioStreamReader"));
        let _wire_ref = doc.dom.insert(
            root,
            InstanceBuilder::new("Wire")
                .with_property("SourceInstance", writer_ref)
                .with_property("TargetInstance", reader_ref),
        );

        // Verify registered default properties in rostudio-core::doc.
        assert_eq!(
            doc.prop(writer_ref, "SamplingRate"),
            Some(Variant::Int32(48_000))
        );
        assert_eq!(doc.prop(writer_ref, "ChannelCount"), Some(Variant::Int32(1)));
        assert_eq!(
            doc.prop(writer_ref, "BufferSize"),
            Some(Variant::Int32(48_000))
        );
        assert_eq!(
            doc.prop(reader_ref, "SamplesAvailable"),
            Some(Variant::Int32(0))
        );

        let mut registry = AudioStreamRegistry::new();
        registry.sync_wires_from_document(&doc);

        assert_eq!(registry.write(writer_ref, &[0.125, -0.125, 0.5]), 3);
        assert_eq!(registry.samples_available(reader_ref), 3);
        assert_eq!(registry.read(reader_ref, 3), vec![0.125, -0.125, 0.5]);
    }
}
