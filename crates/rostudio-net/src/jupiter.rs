//! Jupiter Operational Transformation (OT) engine for collaborative script editing.
//!
//! Implements the classic client-server Jupiter algorithm (Nichols et al., 1995)
//! over Unicode scalar value (`char`) indices so edits always respect UTF-8
//! code-point boundaries.
//!
//! Each [`Operation`] describes a full-document edit as a normalized list of
//! [`OpComponent`] steps (`Retain`, `Insert`, `Delete`). Two concurrent
//! operations against the same base document are reconciled via [`transform`]
//! (or [`transform_with_tie_break`]) to satisfy the TP1 convergence invariant:
//! `b_prime.apply(&a.apply(doc)?)? == a_prime.apply(&b.apply(doc)?)?`.

use std::collections::VecDeque;
use std::fmt;

/// Error conditions returned by OT construction, application, composition,
/// transformation, and client state transitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtError {
    /// Document or peer operation length did not match the expected character count.
    LengthMismatch { expected: usize, actual: usize },
    /// Requested character offset or span exceeded the document bounds.
    OutOfBounds { pos: usize, len: usize },
    /// Incoming acknowledgement exceeded the client's local revision counter.
    RevisionMismatch { expected: u64, actual: u64 },
}

impl fmt::Display for OtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch { expected, actual } => {
                write!(
                    f,
                    "operation length mismatch: expected {expected} characters, found {actual}"
                )
            }
            Self::OutOfBounds { pos, len } => {
                write!(
                    f,
                    "character position {pos} is out of bounds for {len}-character document"
                )
            }
            Self::RevisionMismatch { expected, actual } => {
                write!(
                    f,
                    "remote revision acknowledgement {actual} exceeds local revision {expected}"
                )
            }
        }
    }
}

impl std::error::Error for OtError {}

/// An atomic step within a document-spanning [`Operation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpComponent {
    /// Advance past `n` Unicode scalar values without modifying them.
    Retain(usize),
    /// Splice the given UTF-8 string into the output at the current offset.
    Insert(String),
    /// Remove the next `n` Unicode scalar values from the input document.
    Delete(usize),
}

/// Tie-breaking rule applied when two concurrent operations insert text at the
/// exact same character offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TieBreak {
    /// Emit the left (`a`) insertion before the right (`b`) insertion.
    LeftFirst,
    /// Emit the right (`b`) insertion before the left (`a`) insertion.
    RightFirst,
}

/// A normalized sequence of [`OpComponent`] steps mapping an input document of
/// [`Operation::base_len`] characters to an output document of
/// [`Operation::target_len`] characters.
///
/// Adjacent steps of the same kind are automatically coalesced and empty steps
/// are omitted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Operation {
    steps: Vec<OpComponent>,
    input_chars: usize,
    output_chars: usize,
}

impl Operation {
    /// Create an empty operation matching a zero-length document.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inspect the normalized sequence of steps in this operation.
    pub fn components(&self) -> &[OpComponent] {
        &self.steps
    }

    /// Keep the next `n` characters unchanged. Zero-length retains are ignored.
    pub fn retain(&mut self, n: usize) -> &mut Self {
        if n == 0 {
            return self;
        }
        self.input_chars += n;
        self.output_chars += n;
        match self.steps.last_mut() {
            Some(OpComponent::Retain(existing)) => *existing += n,
            _ => self.steps.push(OpComponent::Retain(n)),
        }
        self
    }

    /// Insert `text` at the current cursor position. Empty strings are ignored.
    pub fn insert(&mut self, text: impl AsRef<str>) -> &mut Self {
        let fragment = text.as_ref();
        if fragment.is_empty() {
            return self;
        }
        self.output_chars += fragment.chars().count();
        match self.steps.last_mut() {
            Some(OpComponent::Insert(existing)) => existing.push_str(fragment),
            _ => self.steps.push(OpComponent::Insert(fragment.to_owned())),
        }
        self
    }

    /// Delete the next `n` characters from the input document. Zero-length deletes are ignored.
    pub fn delete(&mut self, n: usize) -> &mut Self {
        if n == 0 {
            return self;
        }
        self.input_chars += n;
        match self.steps.last_mut() {
            Some(OpComponent::Delete(existing)) => *existing += n,
            _ => self.steps.push(OpComponent::Delete(n)),
        }
        self
    }

    /// Required character count of any input document this operation can be applied to.
    pub fn base_len(&self) -> usize {
        self.input_chars
    }

    /// Character count of the document produced after applying this operation.
    pub fn target_len(&self) -> usize {
        self.output_chars
    }

    /// Returns `true` when applying this operation performs no insertions or deletions.
    pub fn is_noop(&self) -> bool {
        self.steps
            .iter()
            .all(|step| matches!(step, OpComponent::Retain(_)))
    }

    /// Build a single-insertion operation at character offset `pos` in a document
    /// of length `doc_char_len`.
    pub fn from_insert(
        doc_char_len: usize,
        pos: usize,
        text: impl AsRef<str>,
    ) -> Result<Self, OtError> {
        if pos > doc_char_len {
            return Err(OtError::OutOfBounds {
                pos,
                len: doc_char_len,
            });
        }
        let mut op = Self::new();
        op.retain(pos).insert(text).retain(doc_char_len - pos);
        Ok(op)
    }

    /// Build a single-deletion operation removing `del_len` characters starting
    /// at offset `pos` in a document of length `doc_char_len`.
    pub fn from_delete(
        doc_char_len: usize,
        pos: usize,
        del_len: usize,
    ) -> Result<Self, OtError> {
        let end = checked_span_end(doc_char_len, pos, del_len)?;
        let mut op = Self::new();
        op.retain(pos).delete(del_len).retain(doc_char_len - end);
        Ok(op)
    }

    /// Build an operation that deletes `del_len` characters at `pos` and inserts
    /// `text` in their place within a document of length `doc_char_len`.
    pub fn from_replace(
        doc_char_len: usize,
        pos: usize,
        del_len: usize,
        text: impl AsRef<str>,
    ) -> Result<Self, OtError> {
        let end = checked_span_end(doc_char_len, pos, del_len)?;
        let mut op = Self::new();
        op.retain(pos)
            .delete(del_len)
            .insert(text)
            .retain(doc_char_len - end);
        Ok(op)
    }

    /// Apply this operation to `doc`, returning the updated text.
    pub fn apply(&self, doc: &str) -> Result<String, OtError> {
        let actual_chars = doc.chars().count();
        if actual_chars != self.input_chars {
            return Err(OtError::LengthMismatch {
                expected: self.input_chars,
                actual: actual_chars,
            });
        }

        let mut result = String::with_capacity(doc.len());
        let mut remaining = doc.chars();

        for step in &self.steps {
            match step {
                OpComponent::Retain(count) => {
                    let before = remaining.as_str();
                    for _ in 0..*count {
                        remaining.next();
                    }
                    let byte_len = before.len() - remaining.as_str().len();
                    result.push_str(&before[..byte_len]);
                }
                OpComponent::Insert(text) => {
                    result.push_str(text);
                }
                OpComponent::Delete(count) => {
                    for _ in 0..*count {
                        remaining.next();
                    }
                }
            }
        }

        Ok(result)
    }

    /// Compose `self` followed sequentially by `next` into a single equivalent
    /// operation such that `self.compose(next)?.apply(doc) == next.apply(&self.apply(doc)?)`.
    pub fn compose(&self, next: &Operation) -> Result<Operation, OtError> {
        if self.output_chars != next.input_chars {
            return Err(OtError::LengthMismatch {
                expected: self.output_chars,
                actual: next.input_chars,
            });
        }

        let mut first = StepReader::from_op(self);
        let mut second = StepReader::from_op(next);
        let mut combined = Operation::new();

        loop {
            match (first.peek(), second.peek()) {
                (None, None) => break,
                // Deletions from the first op happen before the second op sees the document.
                (Some(Span::Remove(n)), _) => {
                    combined.delete(n);
                    first.consume_span(n);
                }
                // Insertions from the second op consume no characters from the first op's output.
                (_, Some(Span::Add(text))) => {
                    combined.insert(text);
                    second.consume_full_add();
                }
                (Some(Span::Keep(a)), Some(Span::Keep(b))) => {
                    let shared = a.min(b);
                    combined.retain(shared);
                    first.consume_span(shared);
                    second.consume_span(shared);
                }
                (Some(Span::Keep(a)), Some(Span::Remove(b))) => {
                    let shared = a.min(b);
                    combined.delete(shared);
                    first.consume_span(shared);
                    second.consume_span(shared);
                }
                (Some(Span::Add(_)), Some(Span::Keep(b))) => {
                    let (chunk, taken) = first.take_add_prefix(b);
                    combined.insert(chunk);
                    second.consume_span(taken);
                }
                (Some(Span::Add(_)), Some(Span::Remove(b))) => {
                    let (_, dropped) = first.take_add_prefix(b);
                    second.consume_span(dropped);
                }
                (None, Some(_)) | (Some(_), None) => {
                    return Err(OtError::LengthMismatch {
                        expected: self.output_chars,
                        actual: next.input_chars,
                    });
                }
            }
        }

        Ok(combined)
    }
}

/// Validate that `[pos, pos + span_len)` lies within `[0, doc_char_len]`.
fn checked_span_end(doc_char_len: usize, pos: usize, span_len: usize) -> Result<usize, OtError> {
    let end = pos.checked_add(span_len).ok_or(OtError::OutOfBounds {
        pos,
        len: doc_char_len,
    })?;
    if end > doc_char_len {
        return Err(OtError::OutOfBounds {
            pos: end,
            len: doc_char_len,
        });
    }
    Ok(end)
}

/// Split `s` at `max_chars` Unicode scalar values, returning `(prefix, rest, prefix_char_count)`.
fn split_prefix_chars(s: &str, max_chars: usize) -> (&str, &str, usize) {
    let mut count = 0usize;
    for (byte_idx, _) in s.char_indices() {
        if count == max_chars {
            return (&s[..byte_idx], &s[byte_idx..], count);
        }
        count += 1;
    }
    (s, "", count)
}

/// Borrowed view of the active portion of an [`OpComponent`] during streaming
/// transformation or composition.
#[derive(Clone, Copy, Debug)]
enum Span<'a> {
    Keep(usize),
    Add(&'a str),
    Remove(usize),
}

/// Forward-only reader over an [`Operation`]'s steps supporting partial span
/// consumption and UTF-8 char-aligned slicing of insertions.
struct StepReader<'a> {
    iter: std::slice::Iter<'a, OpComponent>,
    active: Option<Span<'a>>,
}

impl<'a> StepReader<'a> {
    fn from_op(op: &'a Operation) -> Self {
        let mut reader = Self {
            iter: op.steps.iter(),
            active: None,
        };
        reader.refill();
        reader
    }

    fn refill(&mut self) {
        self.active = None;
        for step in self.iter.by_ref() {
            let span = match step {
                OpComponent::Retain(0) | OpComponent::Delete(0) => continue,
                OpComponent::Insert(s) if s.is_empty() => continue,
                OpComponent::Retain(n) => Span::Keep(*n),
                OpComponent::Insert(s) => Span::Add(s.as_str()),
                OpComponent::Delete(n) => Span::Remove(*n),
            };
            self.active = Some(span);
            break;
        }
    }

    fn peek(&self) -> Option<Span<'a>> {
        self.active
    }

    fn consume_full_add(&mut self) -> &'a str {
        match self.active {
            Some(Span::Add(text)) => {
                self.refill();
                text
            }
            _ => unreachable!("consume_full_add requires an active Add span"),
        }
    }

    fn take_add_prefix(&mut self, max_chars: usize) -> (&'a str, usize) {
        match self.active {
            Some(Span::Add(text)) => {
                let (prefix, rest, taken) = split_prefix_chars(text, max_chars);
                if rest.is_empty() {
                    self.refill();
                } else {
                    self.active = Some(Span::Add(rest));
                }
                (prefix, taken)
            }
            _ => unreachable!("take_add_prefix requires an active Add span"),
        }
    }

    fn consume_span(&mut self, count: usize) {
        match self.active {
            Some(Span::Keep(rem)) => {
                debug_assert!(count <= rem);
                if count == rem {
                    self.refill();
                } else {
                    self.active = Some(Span::Keep(rem - count));
                }
            }
            Some(Span::Remove(rem)) => {
                debug_assert!(count <= rem);
                if count == rem {
                    self.refill();
                } else {
                    self.active = Some(Span::Remove(rem - count));
                }
            }
            _ => unreachable!("consume_span requires an active Keep or Remove span"),
        }
    }
}

/// Transform two concurrent operations `a` and `b` produced against the same
/// base document, returning `(a_prime, b_prime)` satisfying TP1 convergence:
/// `b_prime.apply(&a.apply(doc)?)? == a_prime.apply(&b.apply(doc)?)?`.
///
/// Concurrent insertions at the same offset break ties using [`TieBreak::LeftFirst`].
pub fn transform(a: &Operation, b: &Operation) -> Result<(Operation, Operation), OtError> {
    transform_with_tie_break(a, b, TieBreak::LeftFirst)
}

/// Transform two concurrent operations `a` and `b` against the same base
/// document using an explicit [`TieBreak`] policy for same-offset insertions.
pub fn transform_with_tie_break(
    a: &Operation,
    b: &Operation,
    tie_break: TieBreak,
) -> Result<(Operation, Operation), OtError> {
    if a.base_len() != b.base_len() {
        return Err(OtError::LengthMismatch {
            expected: a.base_len(),
            actual: b.base_len(),
        });
    }

    let mut left = StepReader::from_op(a);
    let mut right = StepReader::from_op(b);
    let mut a_prime = Operation::new();
    let mut b_prime = Operation::new();

    loop {
        match (left.peek(), right.peek()) {
            (None, None) => break,
            (Some(Span::Add(_)), Some(Span::Add(_))) => match tie_break {
                TieBreak::LeftFirst => {
                    let inserted = left.consume_full_add();
                    a_prime.insert(inserted);
                    b_prime.retain(inserted.chars().count());
                }
                TieBreak::RightFirst => {
                    let inserted = right.consume_full_add();
                    a_prime.retain(inserted.chars().count());
                    b_prime.insert(inserted);
                }
            },
            (Some(Span::Add(_)), _) => {
                let inserted = left.consume_full_add();
                a_prime.insert(inserted);
                b_prime.retain(inserted.chars().count());
            }
            (_, Some(Span::Add(_))) => {
                let inserted = right.consume_full_add();
                a_prime.retain(inserted.chars().count());
                b_prime.insert(inserted);
            }
            (Some(Span::Keep(na)), Some(Span::Keep(nb))) => {
                let shared = na.min(nb);
                a_prime.retain(shared);
                b_prime.retain(shared);
                left.consume_span(shared);
                right.consume_span(shared);
            }
            (Some(Span::Remove(na)), Some(Span::Remove(nb))) => {
                let shared = na.min(nb);
                left.consume_span(shared);
                right.consume_span(shared);
            }
            (Some(Span::Remove(na)), Some(Span::Keep(nb))) => {
                let shared = na.min(nb);
                a_prime.delete(shared);
                left.consume_span(shared);
                right.consume_span(shared);
            }
            (Some(Span::Keep(na)), Some(Span::Remove(nb))) => {
                let shared = na.min(nb);
                b_prime.delete(shared);
                left.consume_span(shared);
                right.consume_span(shared);
            }
            (None, Some(_)) | (Some(_), None) => {
                return Err(OtError::LengthMismatch {
                    expected: a.base_len(),
                    actual: b.base_len(),
                });
            }
        }
    }

    Ok((a_prime, b_prime))
}

/// An [`Operation`] tagged with the sender's `(local_rev, remote_rev)` logical
/// clock at the moment it was emitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StampedOp {
    pub local_rev: u64,
    pub remote_rev: u64,
    pub op: Operation,
}

#[derive(Debug, Clone)]
struct InflightEdit {
    seq: u64,
    op: Operation,
}

/// Client-side Jupiter OT state machine tracking a single collaborative script.
///
/// Local edits are applied optimistically and buffered in an outgoing queue
/// until acknowledged by the server. Incoming server operations are transformed
/// against all still-unacknowledged local edits (with server priority on ties)
/// before being applied to the local document.
#[derive(Debug, Clone)]
pub struct JupiterClient {
    document: String,
    client_seq: u64,
    server_seq: u64,
    inflight: VecDeque<InflightEdit>,
}

impl JupiterClient {
    /// Initialize a client synchronized to `initial_text` at revision `(0, 0)`.
    pub fn new(initial_text: impl Into<String>) -> Self {
        Self {
            document: initial_text.into(),
            client_seq: 0,
            server_seq: 0,
            inflight: VecDeque::new(),
        }
    }

    /// Current local document contents.
    pub fn text(&self) -> &str {
        &self.document
    }

    /// Number of local operations generated since initialization or last reset.
    pub fn local_rev(&self) -> u64 {
        self.client_seq
    }

    /// Number of remote server operations integrated since initialization or last reset.
    pub fn remote_rev(&self) -> u64 {
        self.server_seq
    }

    /// Number of local operations still awaiting server acknowledgement.
    pub fn pending_count(&self) -> usize {
        self.inflight.len()
    }

    /// Whether any local operations remain unacknowledged.
    pub fn has_pending(&self) -> bool {
        !self.inflight.is_empty()
    }

    /// Optimistically apply a local operation, enqueue it for reconciliation
    /// against future server messages, and return the [`StampedOp`] to send.
    pub fn apply_local(&mut self, op: Operation) -> Result<StampedOp, OtError> {
        let updated_doc = op.apply(&self.document)?;
        let seq = self.client_seq;
        let outgoing = StampedOp {
            local_rev: seq,
            remote_rev: self.server_seq,
            op: op.clone(),
        };

        self.document = updated_doc;
        self.inflight.push_back(InflightEdit { seq, op });
        self.client_seq += 1;
        Ok(outgoing)
    }

    /// Discard all buffered local operations whose sequence number is strictly
    /// less than `ack_local_rev`.
    pub fn acknowledge(&mut self, ack_local_rev: u64) {
        while let Some(front) = self.inflight.front() {
            if front.seq < ack_local_rev {
                self.inflight.pop_front();
            } else {
                break;
            }
        }
    }

    /// Integrate a server [`StampedOp`] into the client's local state.
    ///
    /// 1. Validates that `remote.remote_rev` does not exceed `self.local_rev()`.
    /// 2. Transforms `remote.op` past every still-unacknowledged local operation
    ///    (`seq >= remote.remote_rev`), giving the server tie-break precedence.
    /// 3. Applies the transformed remote operation to the local document.
    /// 4. Commits the drained/rebased queue, updated text, and incremented
    ///    `remote_rev` atomically on success.
    pub fn receive_remote(&mut self, remote: StampedOp) -> Result<Operation, OtError> {
        if remote.remote_rev > self.client_seq {
            return Err(OtError::RevisionMismatch {
                expected: self.client_seq,
                actual: remote.remote_rev,
            });
        }

        let mut incoming = remote.op;
        let mut rebased = VecDeque::with_capacity(self.inflight.len());

        for entry in &self.inflight {
            if entry.seq < remote.remote_rev {
                continue;
            }
            // Server is authoritative on tie-breaks, so right (incoming) wins.
            let (next_local, next_incoming) =
                transform_with_tie_break(&entry.op, &incoming, TieBreak::RightFirst)?;
            rebased.push_back(InflightEdit {
                seq: entry.seq,
                op: next_local,
            });
            incoming = next_incoming;
        }

        let updated_doc = incoming.apply(&self.document)?;
        self.inflight = rebased;
        self.document = updated_doc;
        self.server_seq += 1;
        Ok(incoming)
    }

    /// Replace the document with a fresh authoritative snapshot and clear all
    /// revision counters and buffered local edits.
    pub fn reset(&mut self, text: impl Into<String>) {
        self.document = text.into();
        self.client_seq = 0;
        self.server_seq = 0;
        self.inflight.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Authoritative server half of a 1:1 Jupiter pair used to verify
    /// end-to-end client/server convergence under arbitrary message interleaving.
    struct MockJupiterServer {
        document: String,
        server_seq: u64,
        client_seq: u64,
        inflight: VecDeque<InflightEdit>,
    }

    impl MockJupiterServer {
        fn new(initial: &str) -> Self {
            Self {
                document: initial.to_owned(),
                server_seq: 0,
                client_seq: 0,
                inflight: VecDeque::new(),
            }
        }

        fn apply_server(&mut self, op: Operation) -> StampedOp {
            self.document = op.apply(&self.document).unwrap();
            let seq = self.server_seq;
            self.inflight.push_back(InflightEdit {
                seq,
                op: op.clone(),
            });
            self.server_seq += 1;
            StampedOp {
                local_rev: seq,
                remote_rev: self.client_seq,
                op,
            }
        }

        fn receive_client(&mut self, msg: StampedOp) {
            while let Some(front) = self.inflight.front() {
                if front.seq < msg.remote_rev {
                    self.inflight.pop_front();
                } else {
                    break;
                }
            }
            let mut incoming = msg.op;
            for entry in &mut self.inflight {
                // Server keeps LeftFirst priority, matching client's RightFirst.
                let (next_srv, next_inc) =
                    transform_with_tie_break(&entry.op, &incoming, TieBreak::LeftFirst).unwrap();
                entry.op = next_srv;
                incoming = next_inc;
            }
            self.document = incoming.apply(&self.document).unwrap();
            self.client_seq += 1;
        }
    }

    #[test]
    fn operation_normalizes_and_tracks_char_lengths() {
        let mut op = Operation::new();
        op.retain(0)
            .retain(2)
            .retain(3)
            .insert("")
            .insert("α")
            .insert("🦊")
            .delete(0)
            .delete(1)
            .delete(2);

        assert_eq!(
            op.components(),
            &[
                OpComponent::Retain(5),
                OpComponent::Insert("α🦊".to_owned()),
                OpComponent::Delete(3),
            ]
        );
        assert_eq!(op.base_len(), 8);
        assert_eq!(op.target_len(), 7);
        assert!(!op.is_noop());

        let mut noop = Operation::new();
        noop.retain(4).insert("").delete(0);
        assert!(noop.is_noop());
        assert_eq!(noop.base_len(), 4);
        assert_eq!(noop.target_len(), 4);
    }

    #[test]
    fn constructors_validate_bounds_and_overflow() {
        assert_eq!(
            Operation::from_insert(5, 6, "x"),
            Err(OtError::OutOfBounds { pos: 6, len: 5 })
        );
        assert_eq!(
            Operation::from_delete(5, 3, 3),
            Err(OtError::OutOfBounds { pos: 6, len: 5 })
        );
        assert_eq!(
            Operation::from_delete(5, usize::MAX, 1),
            Err(OtError::OutOfBounds {
                pos: usize::MAX,
                len: 5
            })
        );
        assert_eq!(
            Operation::from_replace(4, 2, 3, "hi"),
            Err(OtError::OutOfBounds { pos: 5, len: 4 })
        );

        let op = Operation::from_insert(3, 1, "!").unwrap();
        assert_eq!(
            op.apply("ab"),
            Err(OtError::LengthMismatch {
                expected: 3,
                actual: 2
            })
        );
    }

    #[test]
    fn compose_handles_retain_insert_delete_and_unicode_slicing() {
        let base = "hi 🌍!";
        // First: insert "café🚀" after "hi " -> "hi café🚀🌍!"
        let op1 = Operation::from_insert(base.chars().count(), 3, "café🚀").unwrap();
        let mid = op1.apply(base).unwrap();
        assert_eq!(mid, "hi café🚀🌍!");

        // Second: retain "hi ca" (5), delete "fé🚀" (3), insert "ke ", retain "🌍!" (2)
        let mut op2 = Operation::new();
        op2.retain(5).delete(3).insert("ke ").retain(2);
        let expected = op2.apply(&mid).unwrap();
        assert_eq!(expected, "hi cake 🌍!");

        let composed = op1.compose(&op2).unwrap();
        assert_eq!(composed.base_len(), base.chars().count());
        assert_eq!(composed.target_len(), expected.chars().count());
        assert_eq!(composed.apply(base).unwrap(), expected);

        // Chained third op deleting the trailing emoji and bang.
        let op3 = Operation::from_delete(expected.chars().count(), 8, 2).unwrap();
        let all_three = composed.compose(&op3).unwrap();
        assert_eq!(all_three.apply(base).unwrap(), "hi cake ");

        // Length mismatch between op1.target_len() and op2.base_len().
        let bad = Operation::from_insert(99, 0, "z").unwrap();
        assert_eq!(
            op1.compose(&bad),
            Err(OtError::LengthMismatch {
                expected: op1.target_len(),
                actual: 99
            })
        );
    }

    #[test]
    fn tie_breaking_is_deterministic_for_same_offset_inserts() {
        let doc = "print()";
        let len = doc.chars().count();
        let a = Operation::from_insert(len, 6, "'A'").unwrap();
        let b = Operation::from_insert(len, 6, "'B'").unwrap();

        let (a_l, b_l) = transform_with_tie_break(&a, &b, TieBreak::LeftFirst).unwrap();
        let ab_l = b_l.apply(&a.apply(doc).unwrap()).unwrap();
        let ba_l = a_l.apply(&b.apply(doc).unwrap()).unwrap();
        assert_eq!(ab_l, "print('A''B')");
        assert_eq!(ab_l, ba_l);

        let (a_r, b_r) = transform_with_tie_break(&a, &b, TieBreak::RightFirst).unwrap();
        let ab_r = b_r.apply(&a.apply(doc).unwrap()).unwrap();
        let ba_r = a_r.apply(&b.apply(doc).unwrap()).unwrap();
        assert_eq!(ab_r, "print('B''A')");
        assert_eq!(ab_r, ba_r);
    }

    #[test]
    fn tp1_convergence_exhaustive_over_unicode_single_edits() {
        // Mix of 1-byte, 2-byte, 3-byte, and 4-byte UTF-8 scalar values.
        let doc = "aé中🦊z";
        let len = doc.chars().count();
        assert_eq!(len, 5);

        let mut ops = Vec::new();
        for pos in 0..=len {
            ops.push(Operation::from_insert(len, pos, "★").unwrap());
            ops.push(Operation::from_insert(len, pos, "λ!").unwrap());
        }
        for pos in 0..len {
            for del_len in 1..=(len - pos) {
                ops.push(Operation::from_delete(len, pos, del_len).unwrap());
                ops.push(Operation::from_replace(len, pos, del_len, "Δ").unwrap());
            }
        }

        for tie in [TieBreak::LeftFirst, TieBreak::RightFirst] {
            for a in &ops {
                let doc_a = a.apply(doc).unwrap();
                for b in &ops {
                    let doc_b = b.apply(doc).unwrap();
                    let (a_prime, b_prime) = transform_with_tie_break(a, b, tie).unwrap();
                    let ab = b_prime.apply(&doc_a).unwrap();
                    let ba = a_prime.apply(&doc_b).unwrap();
                    assert_eq!(ab, ba, "TP1 violated for a={a:?}, b={b:?}, tie={tie:?}");
                }
            }
        }
    }

    #[test]
    fn transform_handles_overlapping_deletes_and_contained_inserts() {
        let base = "0123456789";
        let len = base.chars().count();

        // Overlapping deletes: [1..6) and [4..8) -> remove [1..8), leaving "089".
        let del_left = Operation::from_delete(len, 1, 5).unwrap();
        let del_right = Operation::from_delete(len, 4, 4).unwrap();
        let (dl_p, dr_p) = transform(&del_left, &del_right).unwrap();
        assert_eq!(dr_p.apply(&del_left.apply(base).unwrap()).unwrap(), "089");
        assert_eq!(dl_p.apply(&del_right.apply(base).unwrap()).unwrap(), "089");

        // Identical deletes cancel to noops.
        let same1 = Operation::from_delete(len, 2, 4).unwrap();
        let same2 = Operation::from_delete(len, 2, 4).unwrap();
        let (s1_p, s2_p) = transform(&same1, &same2).unwrap();
        assert!(s1_p.is_noop());
        assert!(s2_p.is_noop());

        // Insert inside a deleted region survives at the collapse point.
        let ins = Operation::from_insert(len, 5, "XYZ").unwrap();
        let del = Operation::from_delete(len, 2, 6).unwrap();
        let (ins_p, del_p) = transform(&ins, &del).unwrap();
        assert_eq!(del_p.apply(&ins.apply(base).unwrap()).unwrap(), "01XYZ89");
        assert_eq!(ins_p.apply(&del.apply(base).unwrap()).unwrap(), "01XYZ89");
    }

    #[test]
    fn jupiter_client_state_transitions_and_error_atomicity() {
        let mut client = JupiterClient::new("local v = 1");
        assert_eq!(client.text(), "local v = 1");
        assert_eq!(client.local_rev(), 0);
        assert_eq!(client.remote_rev(), 0);
        assert_eq!(client.pending_count(), 0);
        assert!(!client.has_pending());

        // Invalid local op must not mutate client state.
        let bad_local = Operation::from_insert(20, 0, "x").unwrap();
        assert!(matches!(
            client.apply_local(bad_local),
            Err(OtError::LengthMismatch { .. })
        ));
        assert_eq!(client.local_rev(), 0);
        assert_eq!(client.pending_count(), 0);

        // Apply two valid local ops.
        let op1 = Operation::from_insert(client.text().chars().count(), 0, "-- ").unwrap();
        let s1 = client.apply_local(op1).unwrap();
        assert_eq!(s1.local_rev, 0);
        assert_eq!(s1.remote_rev, 0);

        let op2 = Operation::from_insert(client.text().chars().count(), 14, "0").unwrap();
        let s2 = client.apply_local(op2).unwrap();
        assert_eq!(s2.local_rev, 1);
        assert_eq!(s2.remote_rev, 0);
        assert_eq!(client.text(), "-- local v = 10");
        assert_eq!(client.local_rev(), 2);
        assert_eq!(client.pending_count(), 2);
        assert!(client.has_pending());

        // Revision ahead of local_rev is rejected cleanly.
        let future_remote = StampedOp {
            local_rev: 0,
            remote_rev: 5,
            op: Operation::new(),
        };
        assert_eq!(
            client.receive_remote(future_remote),
            Err(OtError::RevisionMismatch {
                expected: 2,
                actual: 5
            })
        );
        assert_eq!(client.pending_count(), 2);

        // Malformed remote op with valid remote_rev must not drain inflight queue.
        let bad_remote = StampedOp {
            local_rev: 0,
            remote_rev: 1,
            op: Operation::from_insert(999, 0, "oops").unwrap(),
        };
        assert!(matches!(
            client.receive_remote(bad_remote),
            Err(OtError::LengthMismatch { .. })
        ));
        assert_eq!(client.pending_count(), 2);
        assert_eq!(client.remote_rev(), 0);

        // Explicit ack drains strictly older sequence numbers.
        client.acknowledge(1);
        assert_eq!(client.pending_count(), 1);
        client.acknowledge(0); // older ack is a no-op
        assert_eq!(client.pending_count(), 1);
        client.acknowledge(2);
        assert_eq!(client.pending_count(), 0);
        assert!(!client.has_pending());

        // Reset restores clean snapshot state.
        client.reset("fresh");
        assert_eq!(client.text(), "fresh");
        assert_eq!(client.local_rev(), 0);
        assert_eq!(client.remote_rev(), 0);
        assert_eq!(client.pending_count(), 0);
    }

    #[test]
    fn jupiter_client_and_server_converge_across_interleaved_unicode_edits() {
        let initial = "local café = '🦊'\n";
        let mut client = JupiterClient::new(initial);
        let mut server = MockJupiterServer::new(initial);

        // Client emits two concurrent edits before receiving anything from server.
        let c0 = client
            .apply_local(
                Operation::from_insert(client.text().chars().count(), 0, "-- client\n").unwrap(),
            )
            .unwrap();
        let c1 = client
            .apply_local(
                Operation::from_replace(client.text().chars().count(), 24, 1, "🐉").unwrap(),
            )
            .unwrap();

        // Server concurrently edits at the exact same offset 0 (tie-break: server first).
        let s0 = server.apply_server(
            Operation::from_insert(server.document.chars().count(), 0, "-- server\n").unwrap(),
        );

        // Server integrates c0, then appends a return line acknowledging c0 (remote_rev = 1).
        server.receive_client(c0);
        let s1 = server.apply_server(
            Operation::from_insert(
                server.document.chars().count(),
                server.document.chars().count(),
                "return café\n",
            )
            .unwrap(),
        );

        // Client integrates s0 (acks 0 local ops) and s1 (acks c0, leaves c1 inflight).
        client.receive_remote(s0).unwrap();
        assert_eq!(client.pending_count(), 2);
        assert_eq!(client.remote_rev(), 1);

        client.receive_remote(s1).unwrap();
        assert_eq!(client.pending_count(), 1);
        assert_eq!(client.remote_rev(), 2);

        // Server integrates c1 and sends a final edit acknowledging c1 (remote_rev = 2).
        server.receive_client(c1);
        let s2 = server.apply_server(
            Operation::from_insert(server.document.chars().count(), 0, "--!strict\n").unwrap(),
        );
        client.receive_remote(s2).unwrap();

        assert_eq!(client.pending_count(), 0);
        assert_eq!(client.remote_rev(), 3);
        assert_eq!(client.text(), server.document);
        assert_eq!(
            client.text(),
            "--!strict\n-- server\n-- client\nlocal café = '🐉'\nreturn café\n"
        );
    }
}
