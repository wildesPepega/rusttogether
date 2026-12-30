//! Watching YouTube Shorts together: the room scrolls through one endless feed.
//! The normal video waits in `resume` meanwhile.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use super::logic::QueueEntry;
use crate::media::VideoMeta;
use crate::youtube::VideoId;
use crate::youtube::shorts::ShortsTopic;

/// Entries per yt-dlp run; YouTube itself delivers pages of about this size.
pub const PAGE: usize = 30;
/// yt-dlp walks through all pages before the wanted one: from here on it starts over.
const LAST_START: usize = 300;
/// Shorts that are looked up before anybody gets to them.
pub const AHEAD: usize = 2;
/// Fewer left than this: get more.
const LOW: usize = 6;
/// Two people who swipe at the same moment move the room by one.
const STEP_GAP: Duration = Duration::from_millis(500);
/// A Short that is still being prepared can be skipped after this long. Every skipped one still costs a
/// yt-dlp run, and too many of those get the server blocked by YouTube.
const STUCK: Duration = Duration::from_secs(5);
/// So many broken ones in a row mean that YouTube refuses, not that the videos are bad.
pub const MAX_FAILURES: u32 = 5;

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
    pub feed: Vec<VideoMeta>,
    pub pos: usize,
    next_start: usize,
    /// Pages in a row without anything new.
    dry: u32,
    pub fetching: bool,
    /// At the end of the feed: goes on when more arrive.
    pub waiting: bool,
    stepped: Instant,
    pub failures: u32,
    pub resume: Option<Resume>,
}

impl Shorts {
    pub fn new(topic: ShortsTopic, run: u64, by: String, resume: Option<Resume>) -> Shorts {
        Shorts {
            topic,
            run,
            by,
            feed: Vec::new(),
            pos: 0,
            next_start: 1,
            dry: 0,
            fetching: false,
            waiting: false,
            stepped: Instant::now(),
            failures: 0,
            resume,
        }
    }

    pub fn next_start(&self) -> usize {
        self.next_start
    }

    /// Adds a page without what this room has seen. When nothing new comes any more, the old ones come again.
    pub fn append(&mut self, page: Vec<VideoMeta>, seen: &mut HashSet<VideoId>) {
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

    pub fn needs_more(&self) -> bool {
        !self.fetching && self.feed.len().saturating_sub(self.pos + 1) < LOW
    }

    pub fn may_step(&self, playable: bool) -> bool {
        !self.waiting && self.stepped.elapsed() >= if playable { STEP_GAP } else { STUCK }
    }

    /// Moves on (or back); false when there is nothing there (yet).
    pub fn step(&mut self, back: bool) -> bool {
        if back {
            if self.pos == 0 {
                return false;
            }
            self.pos -= 1;
        } else if self.pos + 1 < self.feed.len() {
            self.pos += 1;
        } else {
            self.waiting = true;
            return false;
        }
        self.stepped = Instant::now();
        true
    }

    /// Takes the broken current one out; the next one moves up to its place.
    pub fn drop_current(&mut self) -> bool {
        if self.pos < self.feed.len() {
            self.feed.remove(self.pos);
        }
        self.waiting = self.pos >= self.feed.len();
        !self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(from: usize, n: usize) -> Vec<VideoMeta> {
        (from..from + n).map(|i| VideoMeta { id: VideoId::parse(&format!("short{i:06}")).unwrap(), title: String::new(), duration: 0.0 }).collect()
    }

    fn shorts() -> Shorts {
        Shorts::new(ShortsTopic::parse("").unwrap(), 1, "Anna".into(), None)
    }

    #[test]
    fn pages_follow_each_other_without_repeats() {
        let (mut s, mut seen) = (shorts(), HashSet::new());
        s.append(page(0, PAGE), &mut seen);
        assert_eq!((s.feed.len(), s.next_start()), (PAGE, 31));
        s.append(page(PAGE - 1, PAGE), &mut seen);
        assert_eq!(s.feed.len(), 2 * PAGE - 1, "the overlapping one comes once");
        for _ in 0..20 {
            s.append(page(0, PAGE), &mut seen);
        }
        assert!(s.next_start() < LAST_START);
        assert!(s.feed.len() > 2 * PAGE, "never runs dry");
    }

    #[test]
    fn a_small_channel_starts_over() {
        let (mut s, mut seen) = (shorts(), HashSet::new());
        s.append(page(0, 3), &mut seen);
        assert_eq!((s.feed.len(), s.next_start()), (3, 1));
        s.append(page(0, 3), &mut seen);
        assert_eq!(s.feed.len(), 6);
    }

    #[test]
    fn steps_wait_at_the_end() {
        let (mut s, mut seen) = (shorts(), HashSet::new());
        s.append(page(0, 2), &mut seen);
        assert!(!s.step(true), "nothing before the first");
        assert!(s.step(false));
        assert!(!s.may_step(true), "a second swipe right after it does not count");
        assert!(!s.step(false));
        assert!(s.waiting);
    }

    #[test]
    fn a_broken_one_disappears() {
        let (mut s, mut seen) = (shorts(), HashSet::new());
        s.append(page(0, 2), &mut seen);
        assert!(s.drop_current());
        assert_eq!(s.feed[s.pos].id.as_str(), "short000001");
        assert!(!s.drop_current());
        assert!(s.waiting);
    }
}
