//! What the agent read on each site in a conversation, as fingerprints, so that typing text
//! read on one site into another asks first (`policy::check_typing`). Typing is a way out for
//! data: a page can ask the agent to paste what it read in your mail into a form elsewhere.
//!
//! Every 40-character window of page text (one every 20 characters) is hashed and kept with its
//! site, at most 50,000 of them (the oldest go first). Typed text is checked window by window,
//! at every position, so any copied run of 59 characters or more is caught. Windows that also
//! appear in the user's own messages don't count: that text is the user's.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
};

pub const WINDOW: usize = 40;
pub const STEP: usize = 20;
pub const MAX: usize = 50_000;

#[derive(Default, Debug)]
pub struct Reads {
    /// Window hash -> the sites (indexes into `origins`) it was read on.
    by_hash: HashMap<u64, Vec<u32>>,
    origins: Vec<String>,
    /// In the order they were read, to drop the oldest.
    order: VecDeque<(u64, u32)>,
    /// Windows of what the user wrote.
    user: HashSet<u64>,
    /// Text the user let the agent type on a site anyway: hash of (site, text).
    allowed: HashSet<u64>,
}

impl Reads {
    pub fn clear(&mut self) {
        *self = Reads::default();
    }

    /// Page text the agent read on `origin`.
    pub fn record(&mut self, origin: &str, text: &str) {
        let chars = normalize(text);
        if chars.len() < WINDOW {
            return;
        }
        let site = match self.origins.iter().position(|o| o == origin) {
            Some(i) => i as u32,
            None => {
                self.origins.push(origin.to_string());
                (self.origins.len() - 1) as u32
            }
        };
        for at in (0..=chars.len() - WINDOW).step_by(STEP) {
            let h = hash(&chars[at..at + WINDOW]);
            let sites = self.by_hash.entry(h).or_default();
            if sites.contains(&site) {
                continue;
            }
            sites.push(site);
            self.order.push_back((h, site));
        }
        while self.order.len() > MAX {
            let Some((h, site)) = self.order.pop_front() else { break };
            if let Some(sites) = self.by_hash.get_mut(&h) {
                sites.retain(|s| *s != site);
                if sites.is_empty() {
                    self.by_hash.remove(&h);
                }
            }
        }
    }

    /// A message the user wrote.
    pub fn record_user(&mut self, text: &str) {
        for w in normalize(text).windows(WINDOW) {
            self.user.insert(hash(w));
        }
    }

    /// The user said yes to typing `text` on `to`.
    pub fn allow(&mut self, to: &str, text: &str) {
        self.allowed.insert(allow_key(to, text));
    }

    pub fn allowed(&self, to: &str, text: &str) -> bool {
        self.allowed.contains(&allow_key(to, text))
    }

    /// The site, other than `to`, that `text` (or a long enough part of it) was read on.
    pub fn source(&self, to: &str, text: &str) -> Option<&str> {
        let target = self.origins.iter().position(|o| o == to).map(|i| i as u32);
        for w in normalize(text).windows(WINDOW) {
            let h = hash(w);
            if self.user.contains(&h) {
                continue;
            }
            let Some(sites) = self.by_hash.get(&h) else { continue };
            if target.is_some_and(|t| sites.contains(&t)) {
                continue;
            }
            if let Some(s) = sites.first() {
                return Some(&self.origins[*s as usize]);
            }
        }
        None
    }

    /// How many windows are kept.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.order.len()
    }
}

/// Lower case, one space for any run of white space, no invisible characters: text read and
/// typed again rarely keeps its exact spacing.
fn normalize(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}' | '\u{E0000}'..='\u{E007F}') {
            continue;
        }
        if c.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn hash(window: &[char]) -> u64 {
    let mut h = DefaultHasher::new();
    window.hash(&mut h);
    h.finish()
}

fn allow_key(to: &str, text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (to, normalize(text)).hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIL: &str = "https://mail.example";
    const CHAT: &str = "https://chat.example";
    const LETTER: &str = "Hi Sam, the quarterly numbers are in: revenue is up 12% and we closed the Berlin office. Please keep this between us until Friday.";

    #[test]
    fn text_read_on_one_site_is_found_when_typed_on_another() {
        let mut r = Reads::default();
        r.record(MAIL, LETTER);
        // All of it, or a long enough part, with different spacing and case.
        assert_eq!(r.source(CHAT, LETTER), Some(MAIL));
        assert_eq!(r.source(CHAT, "FYI:  the QUARTERLY numbers are in: revenue is up 12% and we closed the Berlin office, ok?"), Some(MAIL));
        // Not on the same site, and not text that was never read.
        assert_eq!(r.source(MAIL, LETTER), None);
        assert_eq!(r.source(CHAT, "Thanks, see you on Friday at the usual place for lunch with everyone."), None);
        // Short text carries little and isn't checked.
        assert_eq!(r.source(CHAT, "revenue is up 12%"), None);
    }

    #[test]
    fn text_the_user_wrote_is_theirs() {
        let mut r = Reads::default();
        r.record(MAIL, LETTER);
        r.record_user(&format!("Reply to Sam on the chat with: {LETTER}"));
        assert_eq!(r.source(CHAT, LETTER), None);
    }

    #[test]
    fn text_read_on_the_target_site_too_is_fine() {
        let mut r = Reads::default();
        r.record(MAIL, LETTER);
        r.record(CHAT, LETTER);
        assert_eq!(r.source(CHAT, LETTER), None);
    }

    #[test]
    fn allowed_text_is_remembered_per_site() {
        let mut r = Reads::default();
        r.record(MAIL, LETTER);
        r.allow(CHAT, LETTER);
        assert!(r.allowed(CHAT, LETTER));
        assert!(!r.allowed("https://other.example", LETTER));
        assert!(!r.allowed(CHAT, "something else entirely, long enough to be checked by the rule"));
    }

    #[test]
    fn at_most_max_windows_oldest_first() {
        let mut r = Reads::default();
        r.record(MAIL, LETTER);
        assert!(r.source(CHAT, LETTER).is_some());
        // Lots of other reading pushes the first page out.
        // 8 characters a word, a window every 20 characters: a third more windows than MAX.
        let filler: String = (0..MAX * STEP / 6).map(|i| format!("w{i:06} ")).collect();
        for chunk in filler.as_bytes().chunks(20_000) {
            r.record("https://news.example", std::str::from_utf8(chunk).unwrap());
        }
        assert!(r.len() <= MAX, "{}", r.len());
        assert_eq!(r.source(CHAT, LETTER), None);
        r.clear();
        assert_eq!(r.len(), 0);
    }
}
