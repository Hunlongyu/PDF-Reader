//! Page numbers stay zero-based locally. Only the service and labels use one-based pages.
use super::*;
use std::ops::Range;

const MAX_PAGES: usize = 20_000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_REQUESTS: usize = 4096;
const LIMIT: &str = "pro.summary.limit";
// Each prior result contributes at most eight points. Reserve room for
// the local group and kind prefix even when every point hits its limit.
const NOTE_CHARS: usize = api::MAX_POINT_CHARS + 24;
const GROUP: usize = 5;
const _: () = assert!(
    GROUP * api::MAX_POINTS * NOTE_CHARS <= api::MAX_CHARS
        && GROUP * api::MAX_POINTS <= api::MAX_INPUTS
);

pub(super) struct Section {
    pub first: usize,
    pub last: usize,
    pub title: String,
    pub root: Option<usize>,
}

impl Section {
    fn new(first: usize, last: usize, title: String) -> Self {
        Self {
            first,
            last,
            title,
            root: None,
        }
    }
}

pub(super) fn sections(
    scope: Scope,
    page: usize,
    count: usize,
    index: usize,
    outline: &[book::Chapter],
) -> Result<Vec<Section>, &'static str> {
    if count == 0 {
        return Err("pro.identity.failed");
    }
    let (first, last, title) = match scope {
        Scope::Current if (1..=count).contains(&page) => (page - 1, page - 1, String::new()),
        Scope::Current => return Err("pro.identity.failed"),
        Scope::Chapter => {
            let c = outline
                .get(index)
                .filter(|c| c.start <= c.end && c.end < count)
                .ok_or("pro.summary.no_chapters")?;
            (c.start, c.end, c.title.clone())
        }
        Scope::All => (0, count - 1, String::new()),
    };
    if last - first >= MAX_PAGES {
        return Err(LIMIT);
    }
    if scope != Scope::All {
        return Ok(vec![Section::new(first, last, title)]);
    }
    // Parent and child bookmarks can overlap, begin on the same page, or
    // leave a preface uncovered. Partition by distinct page starts instead.
    let mut list: Vec<_> = outline
        .iter()
        .filter(|c| c.start < count && c.end >= c.start)
        .map(|c| Section::new(c.start, last, c.title.clone()))
        .collect();
    if list.is_empty() {
        return Ok((0..count)
            .step_by(10)
            .map(|i| Section::new(i, last.min(i + 9), String::new()))
            .collect());
    }
    list.sort_by_key(|section| section.first);
    list.dedup_by_key(|section| section.first);
    if list[0].first > 0 {
        list.insert(0, Section::new(0, last, String::new()));
    }
    for i in 1..list.len() {
        list[i - 1].last = list[i].first - 1;
    }
    Ok(list)
}

enum Job {
    Extract(Range<usize>),
    Combine(Step, Vec<usize>),
}

pub(super) struct Batch {
    pub step: Step,
    pub inputs: Vec<Input>,
    pub origins: Vec<Vec<usize>>,
}

pub(super) struct Plan {
    pub identity: Identity,
    pub label: String,
    pub sections: Vec<Section>,
    pub first: usize,
    pub last: usize,
    pub read: usize,
    pub chars: usize,
    bytes: usize,
    pub sources: Vec<Passage>,
    pub missing: Vec<usize>,
    pub partial: Vec<usize>,
    pub failed: Vec<usize>,
    jobs: Vec<Job>,
    // Unlike wire IDs, these refs always point into sources, even after
    // several levels of reduction. Never trust model-provided page numbers.
    pub results: Vec<Vec<Point>>,
}

impl Plan {
    pub fn new(identity: Identity, label: String, sections: Vec<Section>) -> Self {
        Self {
            identity,
            label,
            first: sections[0].first,
            last: sections.last().unwrap().last,
            sections,
            read: 0,
            chars: 0,
            bytes: 0,
            sources: vec![],
            missing: vec![],
            partial: vec![],
            failed: vec![],
            jobs: vec![],
            results: vec![],
        }
    }

    pub fn pages(&self) -> usize {
        self.last - self.first + 1
    }

    pub fn add(&mut self, data: &Value) -> Result<usize, &'static str> {
        let page = self.first + self.read;

        if page > self.last {
            return Err("pro.error.failed");
        }
        if let Some(items) = batches::page_items(data, page)? {
            if items.is_empty() {
                self.missing.push(page);
            } else if data["partial"].as_bool() == Some(true) {
                self.partial.push(page);
            }
            for item in items {
                self.bytes += size_of::<Passage>()
                    + item.text.capacity()
                    + item.rects.capacity() * size_of::<(f32, f32, f32, f32)>();
                let chars = item.text.chars().count();
                if self.bytes > MAX_BYTES || chars > api::MAX_CHARS {
                    return Err(LIMIT);
                }
                self.chars += chars;
                self.sources.push(item);
            }
        } else {
            self.failed.push(page);
        }
        self.read += 1;
        Ok(self.read)
    }

    // Precompute the exact number of paid steps, independent of response lengths.
    pub fn finish(&mut self) -> Result<(), &'static str> {
        if self.read != self.pages() {
            return Err("pro.error.failed");
        }
        let mut cursor = 0;
        let mut roots = vec![];
        for section in &mut self.sections {
            let mut leaves = vec![];
            while cursor < self.sources.len() && self.sources[cursor].page <= section.last {
                let start = cursor;
                let mut chars = 0;
                while let Some(p) = self.sources.get(cursor)
                    && p.page <= section.last
                    && cursor - start < api::MAX_INPUTS
                {
                    let n = p.text.chars().count();
                    if chars + n > api::MAX_CHARS {
                        break;
                    }
                    chars += n;
                    cursor += 1;
                }
                leaves.push(self.jobs.len());
                self.jobs.push(Job::Extract(start..cursor));
            }
            section.root = reduce(&mut self.jobs, leaves, Step::Chapter);
            roots.extend(section.root);
        }
        reduce(&mut self.jobs, roots, Step::Document);
        if self.jobs.len() > MAX_REQUESTS {
            return Err(LIMIT);
        }
        Ok(())
    }

    pub fn total(&self) -> usize {
        self.jobs.len()
    }

    pub fn note_budget(&self) -> usize {
        self.jobs.len().saturating_sub(1) * api::MAX_POINTS * NOTE_CHARS
    }

    pub fn pending_pages(&self) -> Vec<usize> {
        let mut pages = vec![];
        for job in &self.jobs[self.results.len()..] {
            if let Job::Extract(range) = job {
                pages.extend(self.sources[range.clone()].iter().map(|p| p.page));
            }
        }
        pages.dedup();
        pages
    }

    pub fn next(&self) -> Option<Batch> {
        let mut inputs = vec![];
        let mut origins = vec![];
        let step = match self.jobs.get(self.results.len())? {
            Job::Extract(range) => {
                for i in range.clone() {
                    let p = &self.sources[i];
                    inputs.push(Input {
                        page: p.page + 1,
                        text: p.text.clone(),
                    });
                    origins.push(vec![i]);
                }
                Step::Extract
            }
            Job::Combine(step, previous) => {
                for (i, &job) in previous.iter().enumerate() {
                    for point in &self.results[job] {
                        inputs.push(Input {
                            page: self.sources[point.refs[0]].page + 1,
                            text: format!("[{} {:?}] {}", i + 1, point.kind, point.text),
                        });
                        origins.push(point.refs.clone());
                    }
                }
                *step
            }
        };
        Some(Batch {
            step,
            inputs,
            origins,
        })
    }

    pub fn accept(
        &mut self,
        mut points: Vec<Point>,
        origins: &[Vec<usize>],
    ) -> Result<bool, &'static str> {
        if points.is_empty()
            || points.len() > api::MAX_POINTS
            || self.results.len() >= self.jobs.len()
        {
            return Err("pro.summary.invalid");
        }
        for point in &mut points {
            // Prefer one source per cited input before adding secondary sources.
            let mut refs = vec![];
            for rank in 0..api::MAX_REFS {
                for &index in &point.refs {
                    let ids = origins.get(index).ok_or("pro.summary.invalid")?;
                    if let Some(&source) = ids.get(rank)
                        && !refs.contains(&source)
                        && refs.len() < api::MAX_REFS
                    {
                        refs.push(source);
                    }
                }
            }
            if refs.is_empty() {
                return Err("pro.summary.invalid");
            }
            point.refs = refs;
        }
        self.results.push(points);
        Ok(self.results.len() == self.jobs.len())
    }
}

fn reduce(jobs: &mut Vec<Job>, mut level: Vec<usize>, step: Step) -> Option<usize> {
    while level.len() > 1 {
        level = level
            .chunks(GROUP)
            .map(|group| {
                if group.len() == 1 {
                    return group[0];
                }
                let index = jobs.len();
                jobs.push(Job::Combine(step, group.to_vec()));
                index
            })
            .collect();
    }
    level.pop()
}
