use std::collections::HashSet;

use serde::Serialize;

use crate::db::StoredEntry;
use crate::sponsorblock::{SegAction, Segment};
use crate::youtube::VideoId;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Playback {
    pub video: Option<VideoId>,
    pub playing: bool,
    pub position: f64,
    pub updated_at: f64,
    pub duration: f64,
}

impl Playback {
    pub fn new(now: f64) -> Self {
        Playback { video: None, playing: false, position: 0.0, updated_at: now, duration: 0.0 }
    }
    fn clamp(&self, pos: f64) -> f64 {
        let pos = pos.max(0.0);
        if self.duration > 0.0 { pos.min(self.duration) } else { pos }
    }
    /// Expected position at server time `now`.
    pub fn position_at(&self, now: f64) -> f64 {
        if self.playing {
            self.clamp(self.position + (now - self.updated_at).max(0.0))
        } else {
            self.position
        }
    }
    pub fn play(&mut self, now: f64) {
        self.position = self.position_at(now);
        self.updated_at = now;
        self.playing = true;
    }
    pub fn pause(&mut self, now: f64) {
        self.position = self.position_at(now);
        self.updated_at = now;
        self.playing = false;
    }
    /// Non-finite positions are ignored.
    pub fn seek(&mut self, pos: f64, now: f64) {
        if !pos.is_finite() {
            return;
        }
        self.position = self.clamp(pos);
        self.updated_at = now;
    }
    pub fn load(&mut self, video: VideoId, duration: f64, now: f64) {
        self.video = Some(video);
        self.duration = if duration.is_finite() { duration.max(0.0) } else { 0.0 };
        self.position = 0.0;
        self.playing = false;
        self.updated_at = now;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueueEntry {
    pub id: u64,
    pub video: VideoId,
    pub title: String,
    pub duration: f64,
    pub added_by: String,
}

#[derive(Debug, Default)]
pub struct Queue {
    pub entries: Vec<QueueEntry>,
    next_id: u64,
}

impl Queue {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn push(&mut self, video: VideoId, title: String, duration: f64, added_by: String) -> u64 {
        let id = self.new_id();
        self.entries.push(QueueEntry { id, video, title, duration, added_by });
        id
    }
    pub fn remove(&mut self, id: u64) -> Option<QueueEntry> {
        let i = self.entries.iter().position(|e| e.id == id)?;
        Some(self.entries.remove(i))
    }
    /// Moves an entry to `index` (clamped to the end).
    pub fn move_to(&mut self, id: u64, index: usize) {
        if let Some(e) = self.remove(id) {
            let i = index.min(self.entries.len());
            self.entries.insert(i, e);
        }
    }
    pub fn take(&mut self, id: u64) -> Option<QueueEntry> {
        self.remove(id)
    }
    pub fn pop_front(&mut self) -> Option<QueueEntry> {
        (!self.entries.is_empty()).then(|| self.entries.remove(0))
    }
    pub fn from_stored(v: Vec<StoredEntry>) -> Queue {
        let mut q = Queue::default();
        for e in v {
            if let Some(id) = VideoId::parse(&e.video) {
                q.push(id, e.title, e.duration, e.added_by);
            }
        }
        q
    }
    pub fn to_stored(&self) -> Vec<StoredEntry> {
        self.entries
            .iter()
            .map(|e| StoredEntry {
                video: e.video.as_str().to_string(),
                title: e.title.clone(),
                duration: e.duration,
                added_by: e.added_by.clone(),
            })
            .collect()
    }
}

#[derive(Debug, Default)]
pub struct SkipState {
    suppressed: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkipOutcome {
    SeekTo(f64),
    Advance,
}

impl SkipState {
    pub fn reset(&mut self) {
        self.suppressed.clear();
    }
    pub fn suppress(&mut self, uuid: &str) {
        self.suppressed.insert(uuid.to_string());
    }
    /// A person who seeks into a segment wants to watch it: that segment is not skipped.
    pub fn on_manual_seek(&mut self, segs: &[Segment], pos: f64) {
        for s in segs.iter().filter(|s| s.action == SegAction::Skip && s.start <= pos && pos < s.end) {
            self.suppressed.insert(s.uuid.clone());
        }
    }
    /// The earliest unsuppressed skip segment that is not over yet at `pos`
    /// (a segment already containing `pos` was reached by playback and is due now).
    pub fn next_skip<'a>(&self, segs: &'a [Segment], pos: f64) -> Option<&'a Segment> {
        segs.iter()
            .filter(|s| s.action == SegAction::Skip && !self.suppressed.contains(&s.uuid) && s.end > pos + 0.05)
            .min_by(|a, b| a.start.total_cmp(&b.start))
    }
}

/// Skipping to (almost) the end means: go to the next video instead of seeking past the end.
pub fn skip_outcome(seg: &Segment, duration: f64) -> SkipOutcome {
    if duration > 0.0 && seg.end >= duration - 0.5 { SkipOutcome::Advance } else { SkipOutcome::SeekTo(seg.end) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(c: char) -> VideoId {
        VideoId::parse(&c.to_string().repeat(11)).unwrap()
    }

    fn seg(uuid: &str, start: f64, end: f64, action: SegAction) -> Segment {
        Segment { uuid: uuid.into(), category: "sponsor".into(), action, start, end }
    }

    #[test]
    fn position_advances_only_when_playing() {
        let mut p = Playback::new(100.0);
        p.load(v('a'), 60.0, 100.0);
        assert_eq!(p.position_at(105.0), 0.0);
        p.play(100.0);
        assert_eq!(p.position_at(105.0), 5.0);
        p.pause(107.0);
        assert!(!p.playing);
        assert_eq!(p.position_at(200.0), 7.0);
        p.play(200.0);
        assert_eq!(p.position_at(1000.0), 60.0); // clamped to duration
    }

    #[test]
    fn seek_clamps() {
        let mut p = Playback::new(0.0);
        p.load(v('a'), 60.0, 0.0);
        p.seek(-5.0, 1.0);
        assert_eq!(p.position, 0.0);
        p.seek(99.0, 1.0);
        assert_eq!(p.position, 60.0);
        p.seek(f64::NAN, 1.0);
        assert_eq!(p.position, 60.0);
        p.seek(30.0, 2.0);
        assert_eq!((p.position, p.updated_at), (30.0, 2.0));
    }

    #[test]
    fn load_resets() {
        let mut p = Playback::new(0.0);
        p.load(v('a'), 60.0, 0.0);
        p.play(0.0);
        p.load(v('b'), 30.0, 10.0);
        assert_eq!(p.video, Some(v('b')));
        assert!(!p.playing);
        assert_eq!((p.position, p.duration, p.updated_at), (0.0, 30.0, 10.0));
    }

    #[test]
    fn queue_ops() {
        let mut q = Queue::default();
        let a = q.push(v('a'), "A".into(), 1.0, "x".into());
        let b = q.push(v('b'), "B".into(), 1.0, "x".into());
        let c = q.push(v('c'), "C".into(), 1.0, "x".into());
        assert!(a != b && b != c);
        q.move_to(c, 0);
        assert_eq!(q.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![c, a, b]);
        q.move_to(c, 99);
        assert_eq!(q.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![a, b, c]);
        assert_eq!(q.remove(b).unwrap().title, "B");
        assert!(q.remove(b).is_none());
        assert_eq!(q.take(c).unwrap().title, "C");
        assert_eq!(q.pop_front().unwrap().id, a);
        assert!(q.pop_front().is_none());
        let d = q.push(v('d'), "D".into(), 1.0, "x".into());
        assert!(d > c);
    }

    #[test]
    fn queue_roundtrip_stored() {
        let mut q = Queue::default();
        q.push(v('a'), "A".into(), 12.5, "Anna".into());
        q.push(v('b'), "B".into(), 3.0, "Bob".into());
        let st = q.to_stored();
        assert_eq!(st[0], StoredEntry { video: v('a').as_str().into(), title: "A".into(), duration: 12.5, added_by: "Anna".into() });
        let q2 = Queue::from_stored(st);
        assert_eq!(q2.entries.len(), 2);
        assert_eq!(q2.entries[1].video, v('b'));
        let bad = vec![StoredEntry { video: "bad".into(), title: "x".into(), duration: 0.0, added_by: "y".into() }];
        assert!(Queue::from_stored(bad).entries.is_empty());
    }

    #[test]
    fn manual_seek_suppresses_segment() {
        let segs = vec![seg("s1", 10.0, 20.0, SegAction::Skip), seg("s2", 30.0, 40.0, SegAction::Skip)];
        let mut st = SkipState::default();
        assert_eq!(st.next_skip(&segs, 5.0).unwrap().uuid, "s1");
        st.on_manual_seek(&segs, 15.0);
        assert_eq!(st.next_skip(&segs, 15.0).unwrap().uuid, "s2");
        st.reset();
        assert_eq!(st.next_skip(&segs, 15.0).unwrap().uuid, "s1");
    }

    #[test]
    fn next_skip_ignores_mute_and_past() {
        let segs = vec![
            seg("m", 1.0, 5.0, SegAction::Mute),
            seg("old", 2.0, 8.0, SegAction::Skip),
            seg("next", 12.0, 14.0, SegAction::Skip),
        ];
        let st = SkipState::default();
        assert_eq!(st.next_skip(&segs, 9.0).unwrap().uuid, "next");
        assert_eq!(st.next_skip(&segs, 0.0).unwrap().uuid, "old");
        assert!(st.next_skip(&segs, 14.0).is_none());
    }

    #[test]
    fn skip_to_end_means_advance() {
        assert_eq!(skip_outcome(&seg("a", 90.0, 100.0, SegAction::Skip), 100.0), SkipOutcome::Advance);
        assert_eq!(skip_outcome(&seg("a", 90.0, 99.8, SegAction::Skip), 100.0), SkipOutcome::Advance);
        assert_eq!(skip_outcome(&seg("a", 50.0, 60.0, SegAction::Skip), 100.0), SkipOutcome::SeekTo(60.0));
        assert_eq!(skip_outcome(&seg("a", 50.0, 60.0, SegAction::Skip), 0.0), SkipOutcome::SeekTo(60.0));
    }
}
