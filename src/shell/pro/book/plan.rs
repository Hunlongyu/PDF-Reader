use super::{Revision, segments};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

const LIMIT: &str = "pro.book.limit";
const SOURCE_BYTES: usize = 16 * 1024 * 1024;
const ANSWER_BYTES: usize = 32 * 1024 * 1024;
const MAX_PAIRS: usize = 4096;
const ENTRY_BYTES: usize = 96;
// One service reply (512 KiB) plus locally restored glossary terms. Reclaim
// in batches so a full cache doesn't need sorting after each small reply.
const HEADROOM: usize = 1024 * 1024;
pub(super) const MAX_PAGES: usize = 20_000;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) doc: Revision,
    pub(super) route: String,
    pub(super) from: &'static str,
    pub(super) to: &'static str,
    pub(super) tier: Option<crate::ocr::Tier>,
}

impl Identity {
    // No page numbers: identical passages can recur in a different chapter.
    // A new OCR tier requires preparation again, but unchanged text still hits.
    pub(super) fn key(&self, segment: &segments::Segment) -> Revision {
        let mut hash = Sha256::new();
        hash.update(b"book-v1");
        hash.update(self.doc);
        for s in [self.route.as_str(), self.from, self.to] {
            hash.update((s.len() as u64).to_le_bytes());
            hash.update(s);
        }
        hash.update(segment.digest());
        hash.finalize().into()
    }
}

pub(super) struct Pending {
    pub(super) page: usize,
    pub(super) key: Revision,
    pub(super) segment: Arc<segments::Segment>,
}

struct Page {
    number: usize,
    keys: Vec<Revision>,
}

#[derive(Default)]
pub(super) struct Memory {
    answers: HashMap<Revision, Arc<str>>,
    // Optional alignments contain source fragments. Never serialize them.
    alignments: HashMap<Revision, Vec<(String, String)>>,
    pair_order: VecDeque<Revision>,
    pair_count: usize,
    bytes: usize,
}

impl Memory {
    // No other request can change this document's memory during a batch.
    // Reserve space for the entire response before any text leaves the app.
    pub(super) fn room_for_batch(&self) -> bool {
        self.bytes + HEADROOM <= ANSWER_BYTES
    }

    pub(super) fn answer(&self, key: &Revision) -> Option<Arc<str>> {
        self.answers.get(key).cloned()
    }

    pub(super) fn merge(&mut self, disk: HashMap<Revision, String>) {
        // A disk hit omitted here would be queued for another paid request
        // during extraction. One valid cache file fits in the answer budget.
        let added = disk
            .iter()
            .filter(|(key, _)| !self.answers.contains_key(*key))
            .map(|(_, value)| value.len() + ENTRY_BYTES)
            .sum();
        self.make_room(added, |key| disk.contains_key(key));
        for (key, value) in disk {
            if !self.answers.contains_key(&key) {
                let _ = self.insert(key, value);
            }
        }
    }

    // Prefer to keep small translations for later range and glossary edits.
    fn make_room(&mut self, needed: usize, pinned: impl Fn(&Revision) -> bool) {
        let target = ANSWER_BYTES.saturating_sub(needed);
        if self.bytes <= target {
            return;
        }
        let mut old: Vec<_> = self
            .answers
            .iter()
            .filter(|(key, _)| !pinned(key))
            .map(|(&key, text)| (text.len() + ENTRY_BYTES, key))
            .collect();
        old.sort_unstable();
        while self.bytes > target
            && let Some((size, key)) = old.pop()
        {
            self.answers.remove(&key);
            self.drop_pairs(&key);
            self.bytes -= size;
        }
    }

    pub(super) fn insert(&mut self, key: Revision, value: String) -> Result<(), &'static str> {
        let prior = self.answers.get(&key).map_or(0, |s| s.len() + ENTRY_BYTES);
        let bytes = self.bytes - prior + value.len() + ENTRY_BYTES;
        if bytes > ANSWER_BYTES {
            return Err(LIMIT);
        }
        self.bytes = bytes;
        self.drop_pairs(&key);
        self.answers.insert(key, value.into());
        Ok(())
    }

    fn drop_pairs(&mut self, key: &Revision) {
        if let Some(pairs) = self.alignments.remove(key) {
            self.pair_count -= pairs.len();
            // The usual eviction is at the front. On replacement, remove
            // the previous entry so it cannot evict the refreshed hints.
            if let Some(i) = self.pair_order.iter().position(|k| k == key) {
                self.pair_order.remove(i);
            }
        }
    }

    pub(super) fn remember_pairs(&mut self, key: Revision, pairs: Vec<(String, String)>) {
        self.drop_pairs(&key);
        // Each side is bounded to 48 characters by the service parser.
        if pairs.is_empty() || pairs.len() > MAX_PAIRS || !self.answers.contains_key(&key) {
            return;
        }
        // Keep recent paragraphs usable throughout a long book. Dropping
        // alignment hints never invalidates a paid translation.
        while self.pair_count + pairs.len() > MAX_PAIRS {
            let oldest = self.pair_order[0];
            self.drop_pairs(&oldest);
        }
        self.pair_count += pairs.len();
        self.pair_order.push_back(key);
        self.alignments.insert(key, pairs);
    }

    pub(super) fn pairs(&self, key: &Revision) -> &[(String, String)] {
        self.alignments.get(key).map_or(&[], Vec::as_slice)
    }

    // The cache charges a repeated translation once, but the displayed or
    // copied string contains every occurrence. Measure before allocating.
    pub(super) fn join<'a>(
        &self,
        keys: impl Iterator<Item = &'a Revision> + Clone,
    ) -> Option<String> {
        let mut bytes = 0;
        for key in keys.clone() {
            let answer = self.answers.get(key)?;
            bytes += answer.len() + if bytes == 0 { 0 } else { 2 };
            if bytes > ANSWER_BYTES {
                return None;
            }
        }
        let mut text = String::with_capacity(bytes);
        for key in keys {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&self.answers[key]);
        }
        Some(text)
    }
}

pub(super) struct Plan {
    pub(super) identity: Identity,
    pub(super) label: String,
    pub(super) pages: Vec<usize>,
    glossary: segments::Glossary,
    output: Vec<Page>,
    pending: Vec<Pending>,
    seen: HashSet<Revision>,
    bytes: usize,
    pub(super) read: usize,
    pub(super) missing: usize,
    pub(super) reused: usize,
    pub(super) chars: usize,
    completed_chars: usize,
    pub(super) done: usize,
}

impl Plan {
    pub(super) fn new(
        identity: Identity,
        label: String,
        pages: Vec<usize>,
        glossary: segments::Glossary,
    ) -> Self {
        Self {
            identity,
            label,
            pages,
            glossary,
            output: Vec::new(),
            pending: Vec::new(),
            seen: HashSet::new(),
            bytes: 0,
            read: 0,
            missing: 0,
            reused: 0,
            chars: 0,
            completed_chars: 0,
            done: 0,
        }
    }

    pub(super) fn add(
        &mut self,
        memory: &Memory,
        page: usize,
        source: &str,
        partial: bool,
    ) -> Result<(), &'static str> {
        if self.pages.get(self.read) != Some(&page) {
            return Err("pro.error.failed");
        }
        self.bytes += source.len();
        if self.bytes > SOURCE_BYTES {
            return Err(LIMIT);
        }
        let mut keys = Vec::new();
        if !source.trim().is_empty() {
            for segment in segments::split(source, &self.glossary)? {
                let key = self.identity.key(&segment);
                keys.push(key);
                self.bytes += 128;
                if self.bytes > SOURCE_BYTES {
                    return Err(LIMIT);
                }
                if !self.seen.insert(key) || memory.answers.contains_key(&key) {
                    self.reused += 1;
                    continue;
                }
                self.chars += segment.request().chars().count();
                self.pending.push(Pending {
                    page,
                    key,
                    segment: Arc::new(segment),
                });
            }
        }
        if partial || keys.is_empty() {
            self.missing += 1;
        }
        if !keys.is_empty() {
            self.output.push(Page { number: page, keys });
        }
        self.read += 1;
        Ok(())
    }

    pub(super) fn current(&self) -> Option<&Pending> {
        self.pending.get(self.done)
    }

    // The bilingual pane may have completed some of the planned requests
    // since the preview. Keep the completed prefix and its counters intact.
    pub(super) fn reuse_new_answers(&mut self, memory: &Memory) -> bool {
        let mut i = 0;
        let before = self.pending.len();
        self.pending.retain(|p| {
            let retain = i < self.done || !memory.answers.contains_key(&p.key);
            i += 1;
            if !retain {
                self.chars -= p.segment.request().chars().count();
            }
            retain
        });
        self.reused += before - self.pending.len();
        before != self.pending.len()
    }

    pub(super) fn requests(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn remaining(&self) -> (usize, usize) {
        (
            self.requests() - self.done,
            self.chars - self.completed_chars,
        )
    }

    pub(super) fn reclaim(&self, memory: &mut Memory) {
        // Pin hits and newly completed answers for every output page.
        if self.current().is_some() {
            memory.make_room(HEADROOM, |key| self.seen.contains(key));
        }
    }

    pub(super) fn accept(
        &mut self,
        memory: &mut Memory,
        key: Revision,
        value: String,
    ) -> Result<(), &'static str> {
        let Some(current) = self.current().filter(|item| item.key == key) else {
            return Err("pro.error.response");
        };
        if value.trim().is_empty() {
            return Err("pro.error.response");
        }
        let needed = value.len() + ENTRY_BYTES;
        if needed > ANSWER_BYTES {
            return Err(LIMIT);
        }
        if memory.bytes + needed > ANSWER_BYTES {
            memory.make_room(needed.max(HEADROOM), |key| self.seen.contains(key));
        }
        memory.insert(key, value)?;
        self.completed_chars += current.segment.request().chars().count();
        self.done += 1;
        Ok(())
    }

    pub(super) fn outputs(&self) -> usize {
        self.output.len()
    }

    pub(super) fn result(&self, memory: &Memory, index: usize) -> Option<(usize, String)> {
        let page = self.output.get(index)?;
        let ready = page
            .keys
            .iter()
            .take_while(|key| memory.answers.contains_key(*key));
        let text = memory.join(ready)?;
        Some((page.number, text))
    }

    pub(super) fn combined(&self, memory: &Memory) -> Option<String> {
        memory.join(self.output.iter().flat_map(|page| page.keys.iter()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> Identity {
        Identity {
            doc: [1; 32],
            route: "endpoint:model".into(),
            from: "EN",
            to: "ZH",
            tier: None,
        }
    }
    fn plan(id: Identity, glossary: &str) -> Plan {
        Plan::new(
            id,
            "service".into(),
            vec![0, 2, 5],
            segments::parse(glossary).unwrap(),
        )
    }

    #[test]
    fn replacing_or_evicting_an_answer_drops_its_local_word_pairs() {
        let mut memory = Memory::default();
        let key = [8; 32];
        let pairs = || vec![("river".into(), "河".into())];
        memory.insert(key, "河".into()).unwrap();
        memory.remember_pairs(key, pairs());
        assert_eq!(memory.pairs(&key), pairs());
        memory.insert(key, "河流".into()).unwrap();
        assert!(memory.pairs(&key).is_empty());
        memory.remember_pairs(key, pairs());
        memory.make_room(ANSWER_BYTES, |_| false);
        assert!(memory.pairs(&key).is_empty());
        assert_eq!(memory.pair_count, 0);
        assert!(memory.pair_order.is_empty());
    }

    #[test]
    fn new_pairs_displace_oldest_rows_without_discarding_translations() {
        let mut memory = Memory::default();
        let key = |n: usize| Revision::from(Sha256::digest(n.to_le_bytes()));
        let pairs = |n| vec![("river".into(), "河".into()); n];
        for i in 0..MAX_PAIRS / 2 {
            memory.insert(key(i), "河".into()).unwrap();
            memory.remember_pairs(key(i), pairs(2));
        }
        assert_eq!(memory.pair_count, MAX_PAIRS);
        memory.remember_pairs(key(0), pairs(2)); // Refresh the oldest row.
        assert_eq!(memory.pair_order.len(), MAX_PAIRS / 2);
        let new = key(MAX_PAIRS);
        memory.remember_pairs(new, pairs(3)); // No corresponding answer.
        assert_eq!(memory.pair_count, MAX_PAIRS);
        memory.insert(new, "河".into()).unwrap();
        memory.remember_pairs(new, pairs(3));
        assert_eq!(memory.pair_count, MAX_PAIRS - 1);
        assert_eq!(memory.pairs(&key(0)), pairs(2));
        assert_eq!(memory.pairs(&new), pairs(3));
        for i in [1, 2] {
            assert!(memory.pairs(&key(i)).is_empty());
            assert_eq!(memory.answer(&key(i)).as_deref(), Some("河"));
        }
        assert_eq!(memory.pair_order.len(), memory.alignments.len());
    }

    #[test]
    fn repeat_resume_retry_and_term_changes_only_translate_outstanding_segments() {
        let mut memory = Memory::default();
        let mut p = plan(identity(), "");
        for (i, s) in [(0, "River"), (2, "Hill"), (5, "River")] {
            p.add(&memory, i, s, false).unwrap();
        }
        assert_eq!((p.requests(), p.reused, p.chars), (2, 1, 9));
        assert_eq!(p.remaining(), (2, 9));
        let key = p.current().unwrap().key;
        p.accept(&mut memory, key, "河流".into()).unwrap();
        assert!(p.accept(&mut memory, key, "stale".into()).is_err());
        assert_eq!(p.remaining(), (1, 4));
        let mut resumed = plan(identity(), "");
        for (i, s) in [(0, "River"), (2, "Hill"), (5, "River")] {
            resumed.add(&memory, i, s, false).unwrap();
        }
        assert_eq!((resumed.requests(), resumed.chars), (1, 4));
        let k = resumed.current().unwrap().key;
        resumed.accept(&mut memory, k, "山".into()).unwrap();
        assert_eq!(resumed.remaining(), (0, 0));
        assert_eq!(resumed.combined(&memory).unwrap(), "河流\n\n山\n\n河流");
        let mut edited = plan(identity(), "Hill=丘陵");
        for (i, s) in [(0, "River"), (2, "Hill"), (5, "River")] {
            edited.add(&memory, i, s, false).unwrap();
        }
        assert_eq!(edited.requests(), 1);
        assert_eq!(edited.current().unwrap().page, 2);
    }

    #[test]
    fn reclaim_keeps_current_hits_and_small_prior_answers_until_needed() {
        let mut memory = Memory::default();
        let mut p = plan(identity(), "流域=basin");
        let hit = p
            .identity
            .key(&segments::split("River", &p.glossary).unwrap()[0]);
        memory.insert(hit, "河流".into()).unwrap();
        memory.insert([6; 32], "x".repeat(HEADROOM)).unwrap();
        memory.insert([7; 32], "small".into()).unwrap();
        // Simulate the remainder of a full budget without allocating 32 MiB.
        memory.bytes = ANSWER_BYTES;
        p.add(&memory, 0, "River", false).unwrap();
        p.add(&memory, 2, "流域", false).unwrap();
        p.add(&memory, 5, "海", false).unwrap();
        p.reclaim(&mut memory);
        assert!(memory.answers.contains_key(&hit));
        assert!(!memory.answers.contains_key(&[6; 32]));
        assert!(memory.answers.contains_key(&[7; 32]));
        assert_eq!(p.remaining(), (2, "[[T0001]]海".chars().count()));

        memory.bytes = ANSWER_BYTES;
        let key = p.current().unwrap().key;
        p.accept(&mut memory, key, "basin".into()).unwrap();
        assert!(!memory.answers.contains_key(&[7; 32]));
        assert_eq!(p.remaining(), (1, 1));
        assert_eq!(
            p.accept(&mut memory, p.current().unwrap().key, "sea".into()),
            Err(LIMIT)
        );
        assert_eq!(p.remaining(), (1, 1));
        assert_eq!(p.result(&memory, 0).unwrap().1, "河流");
        assert_eq!(p.result(&memory, 1).unwrap().1, "basin");
        assert!(p.combined(&memory).is_none());
    }

    #[test]
    fn full_memory_does_not_discard_a_saved_translation_before_planning() {
        let mut p = plan(identity(), "");
        let hit = p
            .identity
            .key(&segments::split("saved", &p.glossary).unwrap()[0]);
        let mut memory = Memory::default();
        memory.insert([4; 32], "obsolete".into()).unwrap();
        memory.bytes = ANSWER_BYTES;
        memory.merge(HashMap::from([(hit, "ready".into())]));
        p.add(&memory, 0, "saved", false).unwrap();
        p.reclaim(&mut memory);
        assert_eq!(p.remaining(), (0, 0));
        assert_eq!(p.result(&memory, 0).unwrap().1, "ready");
    }

    #[test]
    fn repeated_keys_cannot_expand_a_page_or_whole_book_past_the_limit() {
        let mut memory = Memory::default();
        let key = [5; 32];
        memory.insert(key, "x".repeat(ANSWER_BYTES / 128)).unwrap();
        let mut p = plan(identity(), "");
        // The answers alone would fit. Intervening paragraph breaks must count.
        p.output.push(Page {
            number: 0,
            keys: vec![key; 128],
        });
        assert!(p.result(&memory, 0).is_none());
        assert!(p.combined(&memory).is_none());
        p.output = (0..128)
            .map(|number| Page {
                number,
                keys: vec![key],
            })
            .collect();
        assert!(p.result(&memory, 0).is_some());
        assert!(p.combined(&memory).is_none());
    }

    #[test]
    fn long_pages_exceed_single_request_and_do_not_mix_providers_or_languages() {
        let memory = Memory::default();
        let mut p = plan(identity(), "");
        let s = (0..3000)
            .map(|n| format!("Paragraph {n}. "))
            .collect::<String>();
        p.add(&memory, 0, &s, false).unwrap();
        assert!(p.chars > 12000 && p.requests() > 1);
        assert!(p.add(&memory, 1, "wrong page", false).is_err());
        let seg = &p.current().unwrap().segment;
        for other in [
            Identity {
                doc: [3; 32],
                ..identity()
            },
            Identity {
                route: "endpoint:other".into(),
                ..identity()
            },
            Identity {
                to: "JA",
                ..identity()
            },
            Identity {
                from: "",
                ..identity()
            },
        ] {
            assert_ne!(identity().key(seg), other.key(seg));
        }
    }
}
