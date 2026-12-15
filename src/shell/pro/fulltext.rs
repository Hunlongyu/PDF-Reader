//! Only an explicit Send in full-document mode may transfer retrieved text.
use super::*;
use std::fmt::Write;

// Empty input means the whole PDF. Reject an invalid range in its entirety
// so a typo can never expand a user's chosen scope.
fn page_numbers(input: &str, count: usize) -> Option<Vec<usize>> {
    if input.trim().is_empty() {
        return Some(Vec::new());
    }
    let page = |s: &str| {
        let s = s.trim();
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<usize>().ok().filter(|n| (1..=count).contains(n))
    };
    let mut selected = vec![false; count];
    for part in input.split([',', '，', '、']) {
        let (a, b) = part
            .split_once(['-', '–', '—', '至'])
            .unwrap_or((part, part));
        let (a, b) = (page(a)?, page(b)?);
        if a > b {
            return None;
        }
        selected[a - 1..b].fill(true);
    }
    Some(
        selected
            .iter()
            .enumerate()
            .filter_map(|(i, &yes)| yes.then_some(i))
            .collect(),
    )
}

pub(super) struct Pending {
    ui: Ui,
    id: u64,
    account: String,
    question: String,
    save_to: Option<Revision>,
}

impl Pending {
    pub(super) fn cancel(self) {
        self.ui.viewport.command("cancelRetrieve", json!(self.id));
    }
}

pub(super) fn context(sources: &[Passage], skipped: usize) -> String {
    let mut text = String::from("Numbered PDF sources (selected passages only).\n");
    if skipped > 0 {
        let _ = writeln!(text, "{skipped} page(s) could not be searched.");
    }
    for (i, source) in sources.iter().enumerate() {
        let _ = writeln!(
            text,
            "\n[{}] PDF page {}\n{}",
            i + 1,
            source.page + 1,
            source.text
        );
    }
    text
}

impl Workspace {
    pub(super) fn retrieve(self, ui: Ui, question: String, route: config::Route) {
        self.chat.cancel();
        let count = ui.state.with_untracked(|s| s.count);
        let Some(pages) = self.page_range.with_untracked(|s| page_numbers(s, count)) else {
            self.chat.error.set(Some("pro.fulltext.invalid"));
            return;
        };
        let total = if pages.is_empty() { count } else { pages.len() };
        let id = self.next.with(|n| {
            *n = n.wrapping_add(1);
            *n
        });
        // Built-in summary commands don't contain any document keywords.
        // Sample across the chosen scope while keeping the user's prompt intact.
        let query = if question == t!("pro.prompt.summarize_text")
            || question == t!("pro.prompt.extract_text")
        {
            "summary"
        } else {
            &question
        };
        let request = json!([id, query, self.installed_tier(), pages]);
        self.chat.lookup.replace(Some(Pending {
            ui,
            id,
            question,
            account: route.conversation(self.config),
            save_to: self.preferences.document(ui),
        }));
        self.chat.progress.set(Some((0, total)));
        self.chat.busy.set(true);
        ui.viewport.command("retrieve", request);
    }
}

fn outcome(data: &Value, skipped: usize) -> Result<Vec<Passage>, &'static str> {
    match data["error"].as_str() {
        Some("") => {}
        Some("pdf.no_copy") => return Err("pro.error.permission"),
        Some("pdf.page_index" | "pdf.invalid_query") => return Err("pro.fulltext.invalid"),
        Some("pdf.selection_limit") => return Err("pro.fulltext.limit"),
        Some("pro.ocr.missing") => return Err("pro.ocr.missing"),
        Some("pro.ocr.invalid") => return Err("pro.ocr.invalid"),
        _ => return Err("pro.error.failed"),
    }
    let sources = Vec::<Passage>::deserialize(&data["passages"]).map_err(|_| "pro.error.failed")?;
    if sources.is_empty() {
        return Err(if skipped > 0 {
            "pro.fulltext.incomplete"
        } else {
            "pro.fulltext.empty"
        });
    }
    Ok(sources)
}

impl Ui {
    pub(in crate::shell) fn migrate_chat(self) {
        self.pro.preferences.migrate(self);
    }

    pub(in crate::shell) fn index_progress(self, data: &Value) {
        let Ok((id, done, total)) = <(u64, usize, usize)>::deserialize(data) else {
            return;
        };
        let chat = self.pro.chat;
        if chat.lookup.with(|v| v.as_ref().is_some_and(|q| q.id == id)) {
            chat.progress.set(Some((done, total)));
        }
    }

    pub(in crate::shell) fn retrieved(self, data: &Value) {
        let p = self.pro;
        let Some(id) = data["id"].as_u64() else {
            return;
        };
        let Some(pending) = p.chat.lookup.with(|slot| {
            if slot.as_ref()?.id == id {
                slot.take()
            } else {
                None
            }
        }) else {
            return;
        };
        p.chat.progress.set(None);
        p.chat.busy.set(false);
        // The original job is also cancelled on a tab, PDF or service change.
        // Never retarget a question at whatever endpoint is now selected.
        let Some(route) = p.config.route(Tab::Chat).filter(|r| {
            r.conversation(p.config) == pending.account
                && p.whole.get_untracked()
                && p.question.with_untracked(|q| q.trim() == pending.question)
        }) else {
            return;
        };
        let skipped = data["skipped"].as_u64().unwrap_or_default() as usize;
        match outcome(data, skipped) {
            Ok(sources) => p.ask(
                self,
                pending.question,
                route,
                sources,
                skipped,
                pending.save_to,
            ),
            Err(error) => {
                if matches!(error, "pro.ocr.missing" | "pro.ocr.invalid") {
                    p.models.unavailable(self, Some(error));
                }
                p.chat.error.set(Some(error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_is_one_based_deduplicated_and_never_silently_expanded() {
        assert_eq!(page_numbers(" ", 10), Some(vec![]));
        assert_eq!(
            page_numbers("7，1, 3-4、4至5", 7),
            Some(vec![0, 2, 3, 4, 6])
        );
        for invalid in [
            "0",
            "3-1",
            "1,",
            "1,?,5",
            "1-4-7",
            "2–8",
            "+1",
            "-3",
            "999999999999999999999",
        ] {
            assert_eq!(page_numbers(invalid, 7), None);
        }
    }

    #[test]
    fn no_matches_or_failed_pages_cannot_fall_back_to_an_ungrounded_request() {
        let mut data = json!({"error":"","passages":[]});
        assert_eq!(outcome(&data, 0).unwrap_err(), "pro.fulltext.empty");
        assert_eq!(outcome(&data, 4).unwrap_err(), "pro.fulltext.incomplete");
        data["error"] = "pdf.no_copy".into();
        assert_eq!(outcome(&data, 0).unwrap_err(), "pro.error.permission");
        data["error"] = "pdf.selection_limit".into();
        assert_eq!(outcome(&data, 0).unwrap_err(), "pro.fulltext.limit");
    }

    #[test]
    fn numbering_matches_page_links_and_never_sends_geometry() {
        let source = |page| Passage {
            page,
            text: "原始依据".into(),
            rects: vec![(12.34, 2., 3., 4.)],
        };
        let prompt = context(&[source(0), source(38)], 3);
        assert!(prompt.contains("[1] PDF page 1\n原始依据"));
        assert!(prompt.contains("[2] PDF page 39\n原始依据"));
        assert!(prompt.contains("3 page(s)"));
        assert!(!prompt.contains("12.34"));
    }
}
