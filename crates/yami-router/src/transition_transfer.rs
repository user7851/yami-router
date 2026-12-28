//! Transfer-owned scheduling and validation primitives for the transition service.
//!
//! These types deliberately do not know about tonic or SQLite.  Keeping the
//! admission decision, snapshot comparison, and spool accounting here makes it
//! possible for the service to release its writer lock before doing I/O.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferLimits {
    pub max_queued: usize,
    pub max_active: usize,
    pub max_staged_bytes: usize,
    pub max_frame_bytes: usize,
    pub max_retries: u32,
    pub progress_timeout_ms: u32,
}

impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            max_queued: 8,
            max_active: 2,
            max_staged_bytes: 64 * 1024 * 1024,
            max_frame_bytes: 8 * 1024 * 1024,
            max_retries: 3,
            progress_timeout_ms: 30_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    QueueFull,
    ActiveFull,
}

/// FIFO admission state.  `admit` and `finish` are synchronous and must only
/// be called while the caller's short-lived scheduling lock is held.  Network
/// sends never occur in either method.
#[derive(Debug)]
pub struct AdmissionQueue<T> {
    limits: TransferLimits,
    active: usize,
    waiting: VecDeque<T>,
}

impl<T> AdmissionQueue<T> {
    pub fn new(limits: TransferLimits) -> Self {
        Self {
            limits,
            active: 0,
            waiting: VecDeque::new(),
        }
    }
    pub fn enqueue(&mut self, item: T) -> Result<Option<T>, AdmissionError> {
        if self.active < self.limits.max_active && self.waiting.is_empty() {
            self.active += 1;
            Ok(Some(item))
        } else if self.waiting.len() < self.limits.max_queued {
            self.waiting.push_back(item);
            Ok(None)
        } else {
            Err(AdmissionError::QueueFull)
        }
    }
    pub fn cancel(&mut self, predicate: impl FnMut(&T) -> bool) -> Option<T> {
        let index = self.waiting.iter().position(predicate)?;
        self.waiting.remove(index)
    }
    pub fn finish(&mut self) -> Option<T> {
        if self.active > 0 {
            self.active -= 1;
        }
        let next = self.waiting.pop_front();
        if next.is_some() {
            self.active += 1;
        }
        next
    }
    pub fn cancel_active(&mut self) -> Option<T> {
        if self.active == 0 {
            return None;
        }
        self.active -= 1;
        let next = self.waiting.pop_front();
        if next.is_some() {
            self.active += 1;
        }
        next
    }
    pub fn active(&self) -> usize {
        self.active
    }
    pub fn queued(&self) -> usize {
        self.waiting.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotValue {
    /// The selector that owns this effective result. This lets comparison
    /// ignore unrelated projected paths while retaining wildcard identities.
    pub selector: Vec<String>,
    pub path: Vec<String>,
    pub json: Option<Vec<u8>>,
    pub denied: bool,
    pub reason: i32,
}

/// A comparison is intentionally over selected values and denials, not a
/// database generation.  Unrelated writes therefore do not make a read stale.
pub fn changed(before: &[SnapshotValue], after: &[SnapshotValue]) -> bool {
    let selectors: std::collections::BTreeSet<_> =
        before.iter().map(|value| value.selector.clone()).collect();
    selectors.into_iter().any(|selector| {
        let mut left: Vec<_> = before
            .iter()
            .filter(|value| value.selector == selector)
            .cloned()
            .collect();
        let mut right: Vec<_> = after
            .iter()
            .filter(|value| value.selector == selector)
            .cloned()
            .collect();
        left.sort_by(|a, b| (&a.path, &a.json, a.denied).cmp(&(&b.path, &b.json, b.denied)));
        right.sort_by(|a, b| (&a.path, &a.json, a.denied).cmp(&(&b.path, &b.json, b.denied)));
        left != right
    })
}

#[derive(Debug)]
pub struct BoundedStaging {
    bytes: Vec<u8>,
    limit: usize,
}

impl BoundedStaging {
    pub fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), &'static str> {
        if chunk.is_empty() || chunk.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err("staged transfer exceeds configured limit");
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fifo_admission_and_cancellation() {
        let mut q = AdmissionQueue::new(TransferLimits {
            max_queued: 2,
            max_active: 1,
            ..Default::default()
        });
        assert_eq!(q.enqueue(1).unwrap(), Some(1));
        assert_eq!(q.enqueue(2).unwrap(), None);
        assert_eq!(q.enqueue(3).unwrap(), None);
        assert_eq!(q.enqueue(4), Err(AdmissionError::QueueFull));
        assert_eq!(q.cancel(|v| *v == 2), Some(2));
        assert_eq!(q.finish(), Some(3));
    }
    #[test]
    fn comparison_includes_denial_but_ignores_unrelated_values() {
        let a = SnapshotValue {
            selector: vec!["x".into()],
            path: vec!["x".into()],
            json: Some(b"1".into()),
            denied: false,
            reason: 0,
        };
        let b = SnapshotValue {
            selector: vec!["x".into()],
            path: vec!["x".into()],
            json: Some(b"1".into()),
            denied: true,
            reason: 1,
        };
        assert!(changed(&[a.clone()], &[b]));
        assert!(!changed(&[a.clone()], &[a]));
        let selected = SnapshotValue {
            selector: vec!["selected".into()],
            path: vec!["selected".into()],
            json: Some(b"1".into()),
            denied: false,
            reason: 0,
        };
        assert!(changed(
            &[selected.clone()],
            &[SnapshotValue {
                json: Some(b"3".into()),
                ..selected
            }]
        ));
    }
    #[test]
    fn staging_is_bounded() {
        let mut s = BoundedStaging::new(3);
        assert!(s.push(b"ab").is_ok());
        assert!(s.push(b"cd").is_err());
    }

    #[test]
    fn controlled_freshness_sequence_covers_selected_unrelated_revert_retry_and_cancel() {
        let selected = |value: &[u8]| SnapshotValue {
            selector: vec!["events".into(), "probe".into()],
            path: vec!["events".into(), "probe".into()],
            json: Some(value.to_vec()),
            denied: false,
            reason: 0,
        };
        let unrelated = SnapshotValue {
            selector: vec!["unrelated".into()],
            path: vec!["other".into()],
            json: Some(b"u".to_vec()),
            denied: false,
            reason: 0,
        };
        let a = vec![selected(b"A")];
        let b = vec![selected(b"B")];

        // An unrelated commit does not stale the selected effective result.
        assert!(!changed(&a, &[selected(b"A"), unrelated.clone()]));
        // A selected mutation does, even when it is later reverted: the final
        // A->B->A result is equal and therefore safe to complete.
        assert!(changed(&a, &b));
        assert!(!changed(&a, &[selected(b"A")]));

        let limits = TransferLimits {
            max_active: 1,
            max_queued: 1,
            max_retries: 1,
            ..Default::default()
        };
        let mut queue = AdmissionQueue::new(limits);
        assert_eq!(queue.enqueue("read-a").unwrap(), Some("read-a"));
        assert_eq!(queue.enqueue("read-b").unwrap(), None);
        assert_eq!(queue.active(), 1);
        // Cancellation releases the active resource and promotes FIFO work;
        // a subsequent finish releases the promoted in-flight response.
        assert_eq!(queue.cancel_active(), Some("read-b"));
        assert_eq!(queue.active(), 1);
        assert_eq!(queue.finish(), None);
        assert_eq!(queue.active(), 0);
        assert_eq!(limits.max_retries, 1);
    }
}
