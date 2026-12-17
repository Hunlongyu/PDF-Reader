//! One source paragraph always maps to one translated paragraph and its PDF boxes.
use super::*;
use std::collections::HashSet;

pub(super) struct Row {
    pub(super) source: Passage,
    pub(super) key: Revision,
}

pub(super) struct Page {
    pub(super) id: u64,
    pub(super) number: usize,
    pub(super) partial: bool,
    pub(super) rows: Vec<Row>,
}

impl PartialEq for Page {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[derive(Default)]
pub(super) struct Batch {
    pub(super) texts: Vec<String>,
    pub(super) keys: Vec<Revision>,
}

impl Page {
    pub(super) fn read(
        id: u64,
        number: usize,
        data: &Value,
        identity: &Identity,
    ) -> Result<Rc<Self>, &'static str> {
        let invalid = "pro.error.failed";
        if Book::check_page(data)? != number {
            return Err(invalid);
        }
        let passages = Vec::<Passage>::deserialize(&data["passages"]).map_err(|_| invalid)?;
        let mut rows = Vec::with_capacity(passages.len());
        let terms = segments::Glossary::default();
        for source in passages {
            if source.page != number || source.rects.is_empty() || source.text.trim().is_empty() {
                return Err(invalid);
            }
            // Very long unbroken PDF text objects may exceed the transport
            // limit. Their pieces retain the bounding boxes of the source.
            for segment in segments::split(&source.text, &terms)? {
                rows.push(Row {
                    key: identity.key(&segment),
                    source: Passage {
                        page: number,
                        text: segment.original,
                        rects: source.rects.clone(),
                    },
                });
            }
        }
        Ok(Rc::new(Self {
            id,
            number,
            partial: data["partial"].as_bool().unwrap_or_default(),
            rows,
        }))
    }

    // Match large documents' request budget. Deduplicate within the request
    // too, e.g. a table in which many cells have identical values.
    pub(super) fn batch(&self, memory: &Memory, single: bool) -> Batch {
        let mut batch = Batch::default();
        let mut chars = 0;
        let mut seen = HashSet::new();
        for row in &self.rows {
            if memory.answer(&row.key).is_some() || !seen.insert(row.key) {
                continue;
            }
            chars += row.source.text.chars().count();
            if chars > 2000 {
                break;
            }
            batch.keys.push(row.key);
            batch.texts.push(row.source.text.clone());
            if single || batch.keys.len() == 24 {
                break;
            }
        }
        batch
    }

    pub(super) fn summary(&self, memory: &Memory) -> (usize, usize) {
        let mut done = 0;
        let mut chars = 0;
        let mut seen = HashSet::new();
        for row in &self.rows {
            if memory.answer(&row.key).is_some() {
                done += 1;
            } else if seen.insert(row.key) {
                chars += row.source.text.chars().count();
            }
        }
        (done, chars)
    }

    pub(super) fn copy(&self, memory: &Memory) -> Option<String> {
        memory.join(self.rows.iter().map(|r| &r.key))
    }
}
