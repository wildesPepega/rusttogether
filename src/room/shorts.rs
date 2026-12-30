//! Watching YouTube Shorts together: the room scrolls through one endless feed.
//! The normal video waits in `resume` meanwhile.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::logic::QueueEntry;
use crate::media::VideoMeta;
use crate::youtube::VideoId;
use crate::youtube::shorts::ShortsTopic;

/// YouTube itself delivers pages of about this size.
pub const PAGE: usize = 30;
/// yt-dlp walks through all pages before the wanted one: from here on it starts over.
const LAST_START: usize = 300;
/// One yt-dlp run takes 3 s and more, people scroll faster than that.
const READY_AHEAD: usize = 5;
/// Leaves one of the four default lookups to searches and links.
const PARALLEL: usize = 3;
const LOW: usize = 12;
/// Two people who swipe at the same moment move the room by one.
const STEP_GAP: Duration = Duration::from_millis(500);
/// So many broken ones in a row mean that YouTube refuses, not that the videos are bad.
const MAX_FAILURES: u32 = 5;

pub struct Resume {
    pub entry: QueueEntry,
    pub position: f64,
    pub playing: bool,
}

pub struct Shorts {
    pub topic: ShortsTopic,
    /// Results of older requests carry another number.
    pub run: u64,
    pub by: String,
    feed: Vec<VideoMeta>,
    /// Where the current one is, or was before it turned out to be broken.
    pos: usize,
    has_current: bool,
    ready: HashSet<VideoId>,
    preparing: HashSet<VideoId>,
    failures: u32,
    next_start: usize,
    /// Pages in a row without anything new.
    dry: u32,
    fetching: bool,
    pub waiting: bool,
    stepped: Instant,
    pub resume: Option<Resume>,
}

impl Shorts {
    pub fn new(topic: ShortsTopic, run: u64, by: String) -> Shorts {
        Shorts {
            topic,
            run,
            by,
            feed: Vec::new(),
            pos: 0,
            has_current: false,
            ready: HashSet::new(),
            preparing: HashSet::new(),
            failures: 0,
            next_start: 1,
            dry: 0,
            fetching: false,
            waiting: true,
            stepped: Instant::now(),
            resume: None,
        }
    }

    fn after(&self) -> usize {
        (self.pos + usize::from(self.has_current)).min(self.feed.len())
    }

    /// Adds a page without what this room has seen. When nothing new comes any more, the old ones come again.
    pub fn append(&mut self, page: Vec<VideoMeta>, seen: &mut HashSet<VideoId>) {
        self.fetching = false;
        let start = self.next_start;
        let full = page.len() >= PAGE;
        let before = self.feed.len();
        self.feed.extend(page.iter().filter(|m| seen.insert(m.id.clone())).cloned());
        self.dry = if self.feed.len() > before { 0 } else { self.dry + 1 };
        if self.dry >= 3 || (self.dry > 0 && start == 1 && !full) {
            self.dry = 0;
            self.feed.extend(page);
        }
        self.next_start = if full && start + PAGE < LAST_START { start + PAGE } else { 1 };
    }

    pub fn is_empty(&self) -> bool {
        self.feed.is_empty()
    }

    pub fn fetch_failed(&mut self) {
        self.fetching = false;
    }

    pub fn page_to_fetch(&mut self) -> Option<usize> {
        if self.fetching || self.feed.len() - self.after() >= LOW {
            return None;
        }
        self.fetching = true;
        Some(self.next_start)
    }

    pub fn start_preparing(&mut self) -> Vec<VideoId> {
        if self.failures >= MAX_FAILURES {
            return Vec::new();
        }
        // when YouTube starts to refuse, more requests only make it refuse for longer
        let parallel = if self.failures < 2 { PARALLEL } else { 1 };
        let mut out = Vec::new();
        for m in self.feed[self.after()..].iter().take(READY_AHEAD) {
            if self.preparing.len() >= parallel {
                break;
            }
            if !self.ready.contains(&m.id) && self.preparing.insert(m.id.clone()) {
                out.push(m.id.clone());
            }
        }
        out
    }

    /// `duration` is `None` for one that does not play.
    pub fn prepared(&mut self, id: &VideoId, duration: Option<f64>) {
        self.preparing.remove(id);
        match duration {
            Some(d) => {
                self.failures = 0;
                self.ready.insert(id.clone());
                for m in self.feed.iter_mut().filter(|m| m.id == *id) {
                    m.duration = d;
                }
            }
            None => {
                self.failures += 1;
                let after = self.after();
                let mut i = 0;
                self.feed.retain(|m| {
                    i += 1;
                    i <= after || m.id != *id
                });
            }
        }
    }

    pub fn unwatched(&self) -> impl Iterator<Item = &VideoId> {
        self.feed[self.after()..].iter().map(|m| &m.id)
    }

    pub fn refused(&self) -> bool {
        self.failures >= MAX_FAILURES && self.next().is_none()
    }

    fn next_index(&self) -> Option<usize> {
        let after = self.after();
        self.feed[after..].iter().position(|m| self.ready.contains(&m.id)).map(|i| after + i)
    }

    pub fn next(&self) -> Option<&VideoMeta> {
        self.next_index().map(|i| &self.feed[i])
    }

    pub fn previous(&self) -> Option<&VideoMeta> {
        self.pos.checked_sub(1).and_then(|i| self.feed.get(i))
    }

    pub fn may_step(&self) -> bool {
        !self.waiting && self.stepped.elapsed() >= STEP_GAP
    }

    /// The next one that is ready, whatever its place in the feed. `None`: `waiting` is set.
    pub fn step(&mut self) -> Option<VideoMeta> {
        self.waiting = true;
        let i = self.next_index()?;
        let m = self.feed.remove(i);
        self.pos = self.after();
        self.feed.insert(self.pos, m.clone());
        self.arrived();
        Some(m)
    }

    pub fn step_back(&mut self) -> Option<VideoMeta> {
        let m = self.previous()?.clone();
        self.pos -= 1;
        self.arrived();
        Some(m)
    }

    fn arrived(&mut self) {
        self.has_current = true;
        self.waiting = false;
        self.stepped = Instant::now();
    }

    pub fn drop_current(&mut self) {
        if self.has_current {
            let m = self.feed.remove(self.pos);
            self.ready.remove(&m.id);
            self.has_current = false;
            self.failures += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(from: usize, n: usize) -> Vec<VideoMeta> {
        (from..from + n).map(|i| VideoMeta { id: id(i), title: String::new(), duration: 0.0 }).collect()
    }

    fn id(i: usize) -> VideoId {
        VideoId::parse(&format!("short{i:06}")).unwrap()
    }

    fn shorts(n: usize) -> Shorts {
        let mut s = Shorts::new(ShortsTopic::parse("").unwrap(), 1, "Anna".into());
        s.append(page(0, n), &mut HashSet::new());
        s
    }

    #[test]
    fn pages_follow_each_other_without_repeats() {
        let mut seen = HashSet::new();
        let mut s = shorts(0);
        s.append(page(0, PAGE), &mut seen);
        assert_eq!((s.feed.len(), s.next_start), (PAGE, 31));
        s.append(page(PAGE - 1, PAGE), &mut seen);
        assert_eq!(s.feed.len(), 2 * PAGE - 1, "the overlapping one comes once");
        for _ in 0..20 {
            s.append(page(0, PAGE), &mut seen);
        }
        assert!(s.next_start < LAST_START);
        assert!(s.feed.len() > 2 * PAGE, "never runs dry");
    }

    #[test]
    fn a_small_channel_starts_over() {
        let (mut s, mut seen) = (shorts(0), HashSet::new());
        s.append(page(0, 3), &mut seen);
        assert_eq!((s.feed.len(), s.next_start), (3, 1));
        s.append(page(0, 3), &mut seen);
        assert_eq!(s.feed.len(), 6);
    }

    #[test]
    fn a_ready_one_overtakes_a_slow_one() {
        let mut s = shorts(20);
        assert_eq!(s.start_preparing(), [id(0), id(1), id(2)]);
        assert!(s.start_preparing().is_empty(), "only so many at a time");
        s.prepared(&id(1), Some(9.0));
        assert_eq!(s.start_preparing(), [id(3)]);
        let m = s.step().unwrap();
        assert_eq!((m.id, m.duration), (id(1), 9.0));
        assert!(!s.may_step(), "a second swipe right after it does not count");
        assert!(s.step().is_none() && s.waiting);
        s.prepared(&id(0), Some(5.0));
        assert_eq!(s.step().unwrap().id, id(0), "the slow one is not lost");
        assert_eq!(s.step_back().unwrap().id, id(1));
        assert!(s.step_back().is_none());
        assert_eq!(s.next().unwrap().id, id(0));
    }

    #[test]
    fn stops_asking_when_everything_fails() {
        let mut s = shorts(20);
        let mut asked = 0;
        loop {
            let ids = s.start_preparing();
            if ids.is_empty() && s.preparing.is_empty() {
                break;
            }
            asked += ids.len();
            let one = s.preparing.iter().next().unwrap().clone();
            s.prepared(&one, None);
        }
        assert!(s.refused());
        assert_eq!(asked, 5);
    }

    #[test]
    fn a_broken_current_one_disappears() {
        let mut s = shorts(3);
        for i in s.start_preparing() {
            s.prepared(&i, Some(1.0));
        }
        s.step();
        s.drop_current();
        assert_eq!(s.step().unwrap().id, id(1));
        assert!(s.previous().is_none());
    }
}
