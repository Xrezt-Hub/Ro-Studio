//! Clean-room Jupiter Operational Transformation (OT) client state machine for
//! Team Create collaborative script editing.
//!
//! Each text [`Operation`] is a sequence of [`OpComponent`] steps (`Retain`,
//! `Insert`, `Delete`) indexed by Unicode scalar value (`char`) count so edits
//! never split multi-byte UTF-8 sequences. [`transform`] resolves two
//! concurrent operations produced against the same base document into a pair of
//! follow-up operations satisfying the TP1 convergence property:
//! `apply(apply(doc, a), b') == apply(apply(doc, b), a')`.

use std::collections::VecDeque;
use std::fmt;

/// Errors produced while constructing, applying, or transforming OT operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtError {
    /// Operation base length did not match the document or peer operation.
    LengthMismatch { expected: usize, actual: usize },
    /// Character offset or range fell outside the document length.
    OutOfBounds { pos: usize, len: usize },
    /// Remote acknowledgement referenced a revision beyond local history.
    RevisionMismatch { expected: u64, actual: u64 },
}

impl fmt::Display for OtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OtError::LengthMismatch { expected, actual } => {
                write!(f, "OT length mismatch: expected {expected} chars, got {actual}")
            }
            OtError::OutOfBounds { pos, len } => {
                write!(f, "OT span out of bounds: offset {pos} in {len}-char document")
            }
            OtError::RevisionMismatch { expected, actual } => {
                write!(
                    f,
                    "OT revision mismatch: ack {actual} exceeds local revision {expected}"
                )
            }
        }
    }
}

impl std::error::Error for OtError {}

/// One step in a document-spanning text [`Operation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpComponent {
    /// Keep the next `n` characters unchanged.
    Retain(usize),
    /// Insert a UTF-8 string at the current cursor position.
    Insert(String),
    /// Delete the next `n` characters from the base document.
    Delete(usize),
}

/// Deterministic tie-breaking policy when two concurrent operations insert text
/// at the exact same cursor position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TieBreak {
    /// Place `a`'s inserted text before `b`'s inserted text.
    LeftFirst,
    /// Place `b`'s inserted text before `a`'s inserted text.
    RightFirst,
}

/// A normalized sequence of [`OpComponent`] steps transforming a document of
/// length [`Operation::base_len`] into one of length [`Operation::target_len`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Operation {
    components: Vec<OpComponent>,
}

impl Operation {
    pub fn new() -> Self {
        Self {
            components: Vec::new(),
        }
    }

    pub fn components(&self) -> &[OpComponent] {
        &self.components
    }

    /// Append a `Retain(n)` step, merging with a trailing `Retain` if present.
    pub fn retain(&mut self, n: usize) -> &mut Self {
        if n == 0 {
            return self;
        }
        if let Some(OpComponent::Retain(prev)) = self.components.last_mut() {
            *prev += n;
        } else {
            self.components.push(OpComponent::Retain(n));
        }
        self
    }

    /// Append an `Insert(text)` step, merging with a trailing `Insert` if present.
    pub fn insert(&mut self, text: impl AsRef<str>) -> &mut Self {
        let s = text.as_ref();
        if s.is_empty() {
            return self;
        }
        if let Some(OpComponent::Insert(prev)) = self.components.last_mut() {
            prev.push_str(s);
        } else {
            self.components.push(OpComponent::Insert(s.to_owned()));
        }
        self
    }

    /// Append a `Delete(n)` step, merging with a trailing `Delete` if present.
    pub fn delete(&mut self, n: usize) -> &mut Self {
        if n == 0 {
            return self;
        }
        if let Some(OpComponent::Delete(prev)) = self.components.last_mut() {
            *prev += n;
        } else {
            self.components.push(OpComponent::Delete(n));
        }
        self
    }

    /// Character length of the base document this operation expects.
    pub fn base_len(&self) -> usize {
        self.components
            .iter()
            .map(|c| match c {
                OpComponent::Retain(n) | OpComponent::Delete(n) => *n,
                OpComponent::Insert(_) => 0,
            })
            .sum()
    }

    /// Character length of the resulting document after applying this operation.
    pub fn target_len(&self) -> usize {
        self.components
            .iter()
            .map(|c| match c {
                OpComponent::Retain(n) => *n,
                OpComponent::Insert(s) => s.chars().count(),
                OpComponent::Delete(_) => 0,
            })
            .sum()
    }

    /// True if applying this operation leaves every character unchanged.
    pub fn is_noop(&self) -> bool {
        self.components
            .iter()
            .all(|c| matches!(c, OpComponent::Retain(_)))
    }

    /// Construct an operation that inserts `text` at character index `pos` in a
    /// document of `doc_char_len` characters.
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

    /// Construct an operation that deletes `del_len` characters starting at
    /// character index `pos` in a document of `doc_char_len` characters.
    pub fn from_delete(
        doc_char_len: usize,
        pos: usize,
        del_len: usize,
    ) -> Result<Self, OtError> {
        let end = pos.checked_add(del_len).ok_or(OtError::OutOfBounds {
            pos,
            len: doc_char_len,
        })?;
        if end > doc_char_len {
            return Err(OtError::OutOfBounds {
                pos: end,
                len: doc_char_len,
            });
        }
        let mut op = Self::new();
        op.retain(pos).delete(del_len).retain(doc_char_len - end);
        Ok(op)
    }

    /// Construct an operation that replaces `del_len` characters at `pos` with
    /// `text` in a document of `doc_char_len` characters.
    pub fn from_replace(
        doc_char_len: usize,
        pos: usize,
        del_len: usize,
        text: impl AsRef<str>,
    ) -> Result<Self, OtError> {
        let end = pos.checked_add(del_len).ok_or(OtError::OutOfBounds {
            pos,
            len: doc_char_len,
        })?;
        if end > doc_char_len {
            return Err(OtError::OutOfBounds {
                pos: end,
                len: doc_char_len,
            });
        }
        let mut op = Self::new();
        op.retain(pos)
            .delete(del_len)
            .insert(text)
            .retain(doc_char_len - end);
        Ok(op)
    }

    /// Apply this operation to `doc`, returning the transformed string.
    pub fn apply(&self, doc: &str) -> Result<String, OtError> {
        let doc_chars = doc.chars().count();
        let expected = self.base_len();
        if doc_chars != expected {
            return Err(OtError::LengthMismatch {
                expected,
                actual: doc_chars,
            });
        }
        let mut out = String::with_capacity(doc.len());
        let mut iter = doc.chars();
        for comp in &self.components {
            match comp {
                OpComponent::Retain(n) => {
                    for _ in 0..*n {
                        if let Some(ch) = iter.next() {
                            out.push(ch);
                        }
                    }
                }
                OpComponent::Insert(s) => out.push_str(s),
                OpComponent::Delete(n) => {
                    for _ in 0..*n {
                        let _ = iter.next();
                    }
                }
            }
        }
        Ok(out)
    }
}

#[derive(Clone)]
enum CursorItem<'a> {
    Retain(usize),
    Insert(&'a str),
    Delete(usize),
}

struct OpCursor<'a> {
    slice: &'a [OpComponent],
    index: usize,
    current: Option<CursorItem<'a>>,
}

impl<'a> OpCursor<'a> {
    fn new(op: &'a Operation) -> Self {
        let mut cursor = Self {
            slice: &op.components,
            index: 0,
            current: None,
        };
        cursor.advance();
        cursor
    }

    fn advance(&mut self) {
        self.current = self.slice.get(self.index).map(|c| {
            self.index += 1;
            match c {
                OpComponent::Retain(n) => CursorItem::Retain(*n),
                OpComponent::Insert(s) => CursorItem::Insert(s.as_str()),
                OpComponent::Delete(n) => CursorItem::Delete(*n),
            }
        });
    }

    fn peek(&self) -> Option<&CursorItem<'a>> {
        self.current.as_ref()
    }

    fn take_insert(&mut self) -> Option<&'a str> {
        match self.current {
            Some(CursorItem::Insert(s)) => {
                self.advance();
                Some(s)
            }
            _ => None,
        }
    }

    fn consume(&mut self, n: usize) {
        match self.current.as_mut() {
            Some(CursorItem::Retain(rem)) | Some(CursorItem::Delete(rem)) => {
                *rem -= n;
                if *rem == 0 {
                    self.advance();
                }
            }
            _ => unreachable!("consume called on non-span cursor item"),
        }
    }
}

/// Transform two concurrent operations `a` and `b` defined against the same
/// base document, returning `(a_prime, b_prime)` such that:
/// `b_prime.apply(&a.apply(doc)?)? == a_prime.apply(&b.apply(doc)?)?`.
///
/// Ties at identical insert positions place `a` before `b` (`TieBreak::LeftFirst`).
pub fn transform(a: &Operation, b: &Operation) -> Result<(Operation, Operation), OtError> {
    transform_with_tie_break(a, b, TieBreak::LeftFirst)
}

/// Like [`transform`], with an explicit [`TieBreak`] for concurrent inserts at
/// the same cursor position.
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

    let mut ca = OpCursor::new(a);
    let mut cb = OpCursor::new(b);
    let mut a_prime = Operation::new();
    let mut b_prime = Operation::new();

    loop {
        match (ca.peek().cloned(), cb.peek().cloned()) {
            (None, None) => break,
            (Some(CursorItem::Insert(_)), Some(CursorItem::Insert(_))) => match tie_break {
                TieBreak::LeftFirst => {
                    let s = ca.take_insert().unwrap();
                    a_prime.insert(s);
                    b_prime.retain(s.chars().count());
                }
                TieBreak::RightFirst => {
                    let s = cb.take_insert().unwrap();
                    a_prime.retain(s.chars().count());
                    b_prime.insert(s);
                }
            },
            (Some(CursorItem::Insert(_)), _) => {
                let s = ca.take_insert().unwrap();
                a_prime.insert(s);
                b_prime.retain(s.chars().count());
            }
            (_, Some(CursorItem::Insert(_))) => {
                let s = cb.take_insert().unwrap();
                a_prime.retain(s.chars().count());
                b_prime.insert(s);
            }
            (Some(CursorItem::Retain(na)), Some(CursorItem::Retain(nb))) => {
                let m = na.min(nb);
                a_prime.retain(m);
                b_prime.retain(m);
                ca.consume(m);
                cb.consume(m);
            }
            (Some(CursorItem::Delete(na)), Some(CursorItem::Delete(nb))) => {
                let m = na.min(nb);
                ca.consume(m);
                cb.consume(m);
            }
            (Some(CursorItem::Delete(na)), Some(CursorItem::Retain(nb))) => {
                let m = na.min(nb);
                a_prime.delete(m);
                ca.consume(m);
                cb.consume(m);
            }
            (Some(CursorItem::Retain(na)), Some(CursorItem::Delete(nb))) => {
                let m = na.min(nb);
                b_prime.delete(m);
                ca.consume(m);
                cb.consume(m);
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

/// An operation paired with the sender's `(local_rev, remote_rev)` vector clock
/// at the moment it was generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StampedOp {
    pub local_rev: u64,
    pub remote_rev: u64,
    pub op: Operation,
}

/// Client-side Jupiter OT state machine for a single collaborative script.
#[derive(Debug, Clone)]
pub struct JupiterClient {
    text: String,
    local_rev: u64,
    remote_rev: u64,
    pending: VecDeque<(u64, Operation)>,
}

impl JupiterClient {
    /// Start a new Jupiter OT client synchronized to `initial_text` at revision `(0, 0)`.
    pub fn new(initial_text: impl Into<String>) -> Self {
        Self {
            text: initial_text.into(),
            local_rev: 0,
            remote_rev: 0,
            pending: VecDeque::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn local_rev(&self) -> u64 {
        self.local_rev
    }

    pub fn remote_rev(&self) -> u64 {
        self.remote_rev
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Apply a locally generated operation immediately, queue it as
    /// unacknowledged, and return the [`StampedOp`] to transmit to the server.
    pub fn apply_local(&mut self, op: Operation) -> Result<StampedOp, OtError> {
        let next_text = op.apply(&self.text)?;
        let rev = self.local_rev;
        let stamped = StampedOp {
            local_rev: rev,
            remote_rev: self.remote_rev,
            op: op.clone(),
        };
        self.text = next_text;
        self.pending.push_back((rev, op));
        self.local_rev += 1;
        Ok(stamped)
    }

    /// Drop all queued local operations whose revision is strictly less than
    /// `ack_local_rev`.
    pub fn acknowledge(&mut self, ack_local_rev: u64) {
        while let Some(&(rev, _)) = self.pending.front() {
            if rev < ack_local_rev {
                self.pending.pop_front();
            } else {
                break;
            }
        }
    }

    /// Integrate a remote server operation into the local document:
    /// 1. Drain any pending local operations already acknowledged by
    ///    `remote.remote_rev`.
    /// 2. Transform `remote.op` against each remaining unacknowledged local
    ///    operation (giving the server tie-break priority so client and server
    ///    converge).
    /// 3. Apply the transformed remote operation to the local document and
    ///    advance `remote_rev`.
    pub fn receive_remote(&mut self, remote: StampedOp) -> Result<Operation, OtError> {
        if remote.remote_rev > self.local_rev {
            return Err(OtError::RevisionMismatch {
                expected: self.local_rev,
                actual: remote.remote_rev,
            });
        }
        self.acknowledge(remote.remote_rev);

        let mut incoming = remote.op;
        let mut updated_pending = VecDeque::with_capacity(self.pending.len());
        for (rev, local_op) in &self.pending {
            let (new_local, new_incoming) =
                transform_with_tie_break(local_op, &incoming, TieBreak::RightFirst)?;
            updated_pending.push_back((*rev, new_local));
            incoming = new_incoming;
        }

        let next_text = incoming.apply(&self.text)?;
        self.pending = updated_pending;
        self.text = next_text;
        self.remote_rev += 1;
        Ok(incoming)
    }

    /// Reset the client to a fresh authoritative snapshot.
    pub fn reset(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.local_rev = 0;
        self.remote_rev = 0;
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal server-side Jupiter peer for testing client/server convergence.
    struct TestServer {
        text: String,
        server_rev: u64,
        client_rev: u64,
        pending: VecDeque<(u64, Operation)>,
    }

    impl TestServer {
        fn new(initial: &str) -> Self {
            Self {
                text: initial.to_owned(),
                server_rev: 0,
                client_rev: 0,
                pending: VecDeque::new(),
            }
        }

        fn apply_server(&mut self, op: Operation) -> StampedOp {
            self.text = op.apply(&self.text).unwrap();
            let rev = self.server_rev;
            self.pending.push_back((rev, op.clone()));
            self.server_rev += 1;
            StampedOp {
                local_rev: rev,
                remote_rev: self.client_rev,
                op,
            }
        }

        fn receive_client(&mut self, msg: StampedOp) {
            while let Some(&(rev, _)) = self.pending.front() {
                if rev < msg.remote_rev {
                    self.pending.pop_front();
                } else {
                    break;
                }
            }
            let mut incoming = msg.op;
            for (_, srv_op) in &mut self.pending {
                // Server is the authoritative tie-breaker (LeftFirst).
                let (new_srv, new_inc) =
                    transform_with_tie_break(srv_op, &incoming, TieBreak::LeftFirst).unwrap();
                *srv_op = new_srv;
                incoming = new_inc;
            }
            self.text = incoming.apply(&self.text).unwrap();
            self.client_rev += 1;
        }
    }

    #[test]
    fn concurrent_inserts_at_same_and_different_positions_converge() {
        let base = "local x = 1";
        let a = Operation::from_insert(base.chars().count(), 6, "foo_").unwrap();
        let b = Operation::from_insert(base.chars().count(), 6, "bar_").unwrap();

        let (a_prime, b_prime) = transform(&a, &b).unwrap();
        let ab = b_prime.apply(&a.apply(base).unwrap()).unwrap();
        let ba = a_prime.apply(&b.apply(base).unwrap()).unwrap();
        assert_eq!(ab, ba);
        assert_eq!(ab, "local foo_bar_x = 1");

        // Different positions with multi-byte Unicode characters.
        let uni = "return '🦊'";
        let len = uni.chars().count();
        let left = Operation::from_insert(len, 0, "-- é\n").unwrap();
        let right = Operation::from_insert(len, len, " -- ok").unwrap();
        let (l_p, r_p) = transform(&left, &right).unwrap();
        let lr = r_p.apply(&left.apply(uni).unwrap()).unwrap();
        let rl = l_p.apply(&right.apply(uni).unwrap()).unwrap();
        assert_eq!(lr, rl);
        assert_eq!(lr, "-- é\nreturn '🦊' -- ok");
    }

    #[test]
    fn concurrent_and_overlapping_deletes_converge() {
        let base = "abcdefghij";
        let len = base.chars().count();

        // Partial overlap: delete "bcde" (1..5) vs delete "defg" (3..7).
        let a = Operation::from_delete(len, 1, 4).unwrap();
        let b = Operation::from_delete(len, 3, 4).unwrap();
        let (a_p, b_p) = transform(&a, &b).unwrap();
        let ab = b_p.apply(&a.apply(base).unwrap()).unwrap();
        let ba = a_p.apply(&b.apply(base).unwrap()).unwrap();
        assert_eq!(ab, "ahij");
        assert_eq!(ab, ba);

        // Identical delete on both sides.
        let d1 = Operation::from_delete(len, 2, 5).unwrap();
        let d2 = Operation::from_delete(len, 2, 5).unwrap();
        let (d1_p, d2_p) = transform(&d1, &d2).unwrap();
        assert!(d1_p.is_noop());
        assert!(d2_p.is_noop());
        assert_eq!(d2_p.apply(&d1.apply(base).unwrap()).unwrap(), "abhij");
    }

    #[test]
    fn overlapping_insert_and_delete_converge() {
        let base = "function hello() end";
        let len = base.chars().count();

        // Client inserts inside the range the server deletes.
        let ins = Operation::from_insert(len, 12, "_world").unwrap();
        let del = Operation::from_delete(len, 9, 5).unwrap(); // deletes "hello"
        let (ins_p, del_p) = transform(&ins, &del).unwrap();

        let id = del_p.apply(&ins.apply(base).unwrap()).unwrap();
        let di = ins_p.apply(&del.apply(base).unwrap()).unwrap();
        assert_eq!(id, di);
        assert_eq!(id, "function _world() end");
    }

    #[test]
    fn jupiter_client_drains_acknowledgements_and_converges_with_server() {
        let initial = "local n = 0\n";
        let mut client = JupiterClient::new(initial);
        let mut server = TestServer::new(initial);

        // Client queues two local edits before hearing from the server.
        let c1 = client
            .apply_local(
                Operation::from_insert(client.text().chars().count(), 0, "-- c1\n").unwrap(),
            )
            .unwrap();
        let c2 = client
            .apply_local(
                Operation::from_replace(client.text().chars().count(), 16, 1, "42").unwrap(),
            )
            .unwrap();
        assert_eq!(client.pending_count(), 2);
        assert_eq!(client.local_rev(), 2);

        // Concurrently, the server applies its own edit before seeing c1/c2.
        let s1 = server.apply_server(
            Operation::from_insert(server.text.chars().count(), 0, "-- s1\n").unwrap(),
        );

        // Server receives c1, then produces s2 acknowledging c1 (remote_rev = 1).
        server.receive_client(c1);
        let s2 = server.apply_server(
            Operation::from_insert(
                server.text.chars().count(),
                server.text.chars().count(),
                "return n\n",
            )
            .unwrap(),
        );

        // Client receives s1 (acknowledges 0 local ops): both local ops stay pending.
        client.receive_remote(s1).unwrap();
        assert_eq!(client.pending_count(), 2);
        assert_eq!(client.remote_rev(), 1);

        // Client receives s2 (acknowledges c1): c1 is drained, only c2 remains pending.
        client.receive_remote(s2).unwrap();
        assert_eq!(client.pending_count(), 1);
        assert_eq!(client.remote_rev(), 2);

        // Server finally receives c2 and client receives explicit ack for c2.
        server.receive_client(c2);
        client.acknowledge(2);
        assert_eq!(client.pending_count(), 0);
        assert!(!client.has_pending());

        // Client and server have converged to the exact same script text.
        assert_eq!(client.text(), server.text);
        assert_eq!(client.text(), "-- s1\n-- c1\nlocal n = 42\nreturn n\n");
    }
}
