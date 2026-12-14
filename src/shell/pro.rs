//! Document-scoped tools. Automatic translation is opt-in and only runs in the visible panel.
use super::*;
use crate::pro_service::{self, Task};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

mod archive;
mod automatic;
mod chat_settings;
mod config;
mod markdown;
mod ocr;
mod proxy_settings;
mod view;
use super::panel::Tab;
use automatic::Automatic;
use config::Config;
pub(super) use config::{ai_settings, translation_settings};
pub(super) use ocr::{ocr_panel, ocr_settings};
pub(super) use proxy_settings::proxy_settings;
pub(super) use view::{chat, translation};

type Revision = [u8; 32];

#[derive(Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
struct Excerpt {
    page: usize,
    text: String,
    selection: bool,
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Turn {
    question: String,
    excerpt: Option<Excerpt>,
    answer: String,
    model: String,
    // Restored messages are for reading, never implicit context for a new session.
    #[serde(skip)]
    account: String,
}

fn history(turns: &[Turn], account: &str) -> Vec<(String, String)> {
    // Do not forward previous conversations to a newly configured endpoint.
    let start = turns
        .iter()
        .rposition(|t| t.account != account)
        .map_or(0, |i| i + 1);
    turns[start.max(turns.len().saturating_sub(8))..]
        .iter()
        .map(|turn| {
            let question = match &turn.excerpt {
                None => turn.question.clone(),
                Some(excerpt) => format!(
                    "PDF excerpt:\n{}\n\nQuestion:\n{}",
                    excerpt.text, turn.question
                ),
            };
            (question, turn.answer.clone())
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Document {
    revision: Option<Revision>,
    saved: bool,
    turns: Vec<Turn>,
    question: String,
    excerpt: Option<Excerpt>,
    source: String,
    source_page: Option<usize>,
    languages: Option<(&'static str, &'static str)>,
    translation: Option<(String, String)>,
    recognized: String,
    recognized_page: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
struct Reading {
    id: u64,
    selection: bool,
    auto_fill: bool,
    auto_translate: bool,
}

#[derive(Clone, Copy)]
struct Job {
    pending: Stored<Option<Arc<AtomicBool>>>,
    busy: Signal<bool>,
    error: Signal<Option<&'static str>>,
    partial: Signal<String>,
    reading: Signal<Option<Reading>>,
    // Cancelled blocking requests can outlive the visible busy state.
    workers: Signal<usize>,
    failed_read: Signal<Option<bool>>,
}

impl Job {
    fn new() -> Self {
        Self {
            pending: stored(None),
            busy: signal(false),
            error: signal(None),
            partial: signal(String::new()),
            reading: signal(None),
            workers: signal(0),
            failed_read: signal(None),
        }
    }

    fn stop(self) {
        if let Some(flag) = self.pending.replace(None) {
            flag.store(true, Ordering::Release);
        }
        self.busy.set(false);
        self.reading.set(None);
        self.failed_read.set(None);
        self.error.set(None);
    }

    fn cancel(self) {
        self.stop();
        self.partial.set(String::new());
    }

    fn flush(self, buffer: &Mutex<String>) {
        let delta = std::mem::take(&mut *buffer.lock().unwrap());
        if !delta.is_empty() {
            self.partial.update(|s| s.push_str(&delta));
        }
    }

    // Batch token notifications so a long response doesn't force layout for
    // every token. Only the current job may touch this document's composer.
    fn poll(self, flag: Arc<AtomicBool>, buffer: Arc<Mutex<String>>) {
        set_timeout(Duration::from_millis(60), move || {
            if self
                .pending
                .try_with(|current| current.as_ref().is_some_and(|f| Arc::ptr_eq(f, &flag)))
                != Some(true)
            {
                return;
            }
            self.flush(&buffer);
            self.poll(flag, buffer);
        });
    }

    fn run(
        self,
        owner: Owner,
        config: Config,
        route: config::Route,
        request: Task,
        success: impl FnOnce(String) + 'static,
    ) {
        self.cancel();
        let flag = Arc::new(AtomicBool::new(false));
        self.pending.replace(Some(flag.clone()));
        self.busy.set(true);
        self.workers.update(|n| *n += 1);
        let service = config.service(route);
        // A panel can unmount while a request is pending. The reader owns
        // the completion, and a cancelled job may never publish its result.
        owner.run(|| {
            let stream = matches!(request, Task::Chat { .. }).then(|| {
                let buffer = Arc::new(Mutex::new(String::new()));
                self.poll(flag.clone(), buffer.clone());
                buffer
            });
            spawn(async move {
                let worker = flag.clone();
                let output = stream.clone();
                let reply = blocking(move || {
                    let service = service()?;
                    if let Some(buffer) = output {
                        pro_service::run_streaming(service, request, &worker, |delta| {
                            buffer.lock().unwrap().push_str(delta);
                        })
                    } else {
                        pro_service::run(service, request, &worker)
                    }
                })
                .await
                .unwrap_or(Err("pro.error.service"));
                self.workers.update(|n| *n -= 1);
                if flag.load(Ordering::Acquire) {
                    return;
                }
                self.pending.replace(None);
                self.busy.set(false);
                match reply {
                    Ok(text) => {
                        self.partial.set(String::new());
                        success(text);
                    }
                    Err(key) => {
                        // Include the final, not-yet-polled tokens on truncation.
                        if let Some(buffer) = stream {
                            self.flush(&buffer);
                        }
                        self.error.set(Some(key));
                    }
                }
            });
        });
    }
}

#[derive(Clone, Copy)]
pub(super) struct Workspace {
    owner: Owner,
    config: Config,
    proxy: proxy_settings::Settings,
    preferences: chat_settings::Preferences,
    deferred: Stored<Option<Document>>,
    revision: Stored<Option<Revision>>,
    saved: Stored<bool>,
    pub(super) settings_requested: Stored<Option<Tab>>,
    next: Stored<u64>,
    chat: Job,
    translate: Job,
    recognition: Job,
    recognized: Signal<String>,
    recognized_page: Signal<Option<usize>>,
    models: ocr::Models,
    pub(super) search_scans: Signal<bool>,
    automatic: Automatic,
    turns: Signal<Vec<Turn>>,
    question: Signal<String>,
    excerpt: Signal<Option<Excerpt>>,
    source: Signal<String>,
    source_page: Signal<Option<usize>>,
    from: Signal<&'static str>,
    to: Signal<&'static str>,
    translation: Signal<Option<(String, String)>>,
    chat_scroll: ElementRef,
}

impl Workspace {
    pub(super) fn new() -> Self {
        let language = |key: &str, fallback: &'static str| {
            let saved = Storage::get_item(key);
            view::LANGS
                .into_iter()
                .find(|&lang| {
                    Some(lang) == saved.as_deref() && (!lang.is_empty() || fallback.is_empty())
                })
                .unwrap_or(fallback)
        };
        let proxy = proxy_settings::Settings::new();
        let this = Self {
            owner: Owner::current(),
            config: Config::new(proxy.current),
            proxy,
            preferences: chat_settings::Preferences::new(),
            deferred: stored(None),
            revision: stored(None),
            saved: stored(false),
            settings_requested: stored(None),
            next: stored(0),
            chat: Job::new(),
            translate: Job::new(),
            recognition: Job::new(),
            recognized: signal(String::new()),
            recognized_page: signal(None),
            models: ocr::Models::new(),
            search_scans: signal(false),
            automatic: Automatic::new(),
            turns: signal(Vec::new()),
            question: signal(String::new()),
            excerpt: signal(None),
            source: signal(String::new()),
            source_page: signal(None),
            from: signal(language("pro.from", "")),
            to: signal(language(
                "pro.to",
                if i18n::display_locale().language() == "zh" {
                    "ZH"
                } else {
                    "EN"
                },
            )),
            translation: signal(None),
            chat_scroll: element_ref(),
        };
        cleanup(move || {
            for job in [this.chat, this.translate] {
                job.pending.try_with(|pending| {
                    if let Some(flag) = pending {
                        flag.store(true, Ordering::Release);
                    }
                });
            }
        });
        this
    }

    pub(super) fn refresh(self, replaced: bool) {
        self.recognition.cancel();
        self.recognized.set(String::new());
        self.recognized_page.set(None);
        if replaced {
            self.clear_session();
            self.revision.replace(None);
            self.source.set(String::new());
            self.translation.set(None);
        }
        self.chat.cancel();
        self.automatic.cancel();
        self.translate.cancel();
        self.excerpt.set(None);
        self.source_page.set(None);
    }

    pub(super) fn snapshot(self) -> Document {
        if let Some(waiting) = self.deferred.replace(None) {
            return waiting;
        }
        Document {
            revision: self.revision.with(|v| *v),
            saved: self.saved.with(|v| *v),
            turns: self.turns.get_untracked(),
            question: self.question.get_untracked(),
            excerpt: self.excerpt.get_untracked(),
            source: self.source.get_untracked(),
            source_page: self.source_page.get_untracked(),
            languages: Some((self.from.get_untracked(), self.to.get_untracked())),
            translation: self.translation.get_untracked(),
            recognized: self.recognized.get_untracked(),
            recognized_page: self.recognized_page.get_untracked(),
        }
    }

    // A tab path alone doesn't identify a file. Wait until the worker has
    // opened (and, if necessary, unlocked) it before restoring any excerpts.
    pub(super) fn switch_to(self, doc: Document) {
        self.deferred.replace(doc.revision.map(|_| doc));
        self.restore(Document::default());
    }

    pub(super) fn opened(self, revision: Option<Revision>) {
        if let Some(doc) = self.deferred.replace(None) {
            if doc.matches(revision) {
                self.restore(doc);
            }
        } else if self.revision.with(|v| v.is_some() && *v != revision) {
            self.restore(Document::default());
        }
        self.revision.replace(revision);
    }

    fn restore(self, doc: Document) {
        self.revision.replace(doc.revision);
        self.saved.replace(doc.saved);
        self.recognition.cancel();
        self.recognized.set(doc.recognized);
        self.recognized_page.set(doc.recognized_page);
        self.search_scans.set(false);
        self.chat.cancel();
        self.automatic.cancel();
        self.translate.cancel();
        self.turns.set(doc.turns);
        self.question.set(doc.question);
        self.excerpt.set(doc.excerpt);
        self.source.set(doc.source);
        self.source_page.set(doc.source_page);
        if let Some((from, to)) = doc.languages {
            self.from.set(from);
            self.to.set(to);
        }
        self.translation.set(doc.translation);
    }

    fn job(self, tab: Tab) -> Job {
        match tab {
            Tab::Chat => self.chat,
            Tab::Translate => self.translate,
            Tab::Ocr => self.recognition,
            Tab::Search | Tab::Properties | Tab::Bookmarks => unreachable!(),
        }
    }
}

impl Ui {
    pub(super) fn receive_pro_text(self, data: &Value) {
        let p = self.pro;
        let Some(id) = data["id"].as_u64() else {
            return;
        };
        for tab in [Tab::Chat, Tab::Translate, Tab::Ocr] {
            let job = p.job(tab);
            let Some(read) = job.reading.get_untracked().filter(|r| r.id == id) else {
                continue;
            };
            job.reading.set(None);
            if read.auto_fill && (!self.can_fill() || data["error"].as_str() == Some("empty")) {
                return;
            }
            let selection = read.selection;
            let page = data["page"].as_u64().unwrap_or(0) as usize;
            let text = data["text"].as_str().unwrap_or_default();
            let error = match data["error"].as_str() {
                Some("") if page > 0 && !text.is_empty() => None,
                Some("empty") if selection => Some("pro.error.selection"),
                Some("empty") if tab == Tab::Ocr => Some("pro.ocr.empty"),
                Some("empty") => Some("pro.error.page"),
                Some("pro.ocr.missing") => Some("pro.ocr.missing"),
                Some("pro.ocr.invalid") => Some("pro.ocr.invalid"),
                Some("pro.ocr.failed") => Some("pro.ocr.failed"),
                Some("limit") => Some("pro.error.limit"),
                Some("permission") => Some("pro.error.permission"),
                _ => Some("pro.error.failed"),
            };
            if error.is_some() {
                if matches!(error, Some("pro.ocr.missing" | "pro.ocr.invalid")) {
                    p.models.unavailable(error);
                }
                if read.auto_fill {
                    p.automatic.cancel();
                    job.cancel();
                }
                job.failed_read.set(Some(selection));
                job.error.set(error);
            } else if tab == Tab::Ocr {
                p.recognized.set(text.to_owned());
                p.recognized_page.set(Some(page));
            } else if tab == Tab::Chat {
                p.excerpt.set(Some(Excerpt {
                    page,
                    selection,
                    text: text.to_owned(),
                }));
            } else {
                self.set_translation_source(text, Some(page), read.auto_translate);
            }
            return;
        }
    }
}

impl Workspace {
    fn send(self, ui: Ui) {
        let question = self.question.get_untracked().trim().to_owned();
        if ui.state.with_untracked(|s| s.count == 0)
            || self.chat.failed_read.get().is_some()
            || question.is_empty()
            || self.chat.busy.get()
            || self.chat.workers.get_untracked() >= 2
            || self.chat.reading.get().is_some()
        {
            return;
        }
        let excerpt = self.excerpt.get_untracked();
        let Some(route) = self.config.route(Tab::Chat) else {
            self.chat.error.set(Some("pro.error.instance"));
            return;
        };
        let account = route.conversation(self.config);
        let task = Task::Chat {
            history: self.turns.with_untracked(|turns| history(turns, &account)),
            question: question.clone(),
            context: excerpt
                .as_ref()
                .map_or_else(String::new, |e| e.text.clone()),
            chinese: i18n::display_locale().language() == "zh",
        };
        let model = route.label.clone();
        let save_to = self.preferences.document(ui);
        self.chat
            .run(self.owner, self.config, route, task, move |answer| {
                let turn = Turn {
                    question,
                    answer,
                    excerpt,
                    model,
                    account,
                };
                if let Some(revision) = save_to
                    && self.preferences.document(ui) == Some(revision)
                {
                    match archive::append(revision, &turn) {
                        Ok(()) => {
                            self.saved.replace(true);
                            self.preferences.has_saved.set(true);
                        }
                        Err(error) => show_error(t!("pro.chat"), t!(error)),
                    }
                }
                self.turns.update(move |turns| {
                    if turns.len() >= 32 {
                        turns.remove(0);
                    }
                    turns.push(turn);
                });
                self.question.set(String::new());
                self.excerpt.set(None);
            });
    }

    fn clear_session(self) {
        self.saved.replace(false);
        self.chat.cancel();
        self.turns.set(Vec::new());
        self.question.set(String::new());
        self.excerpt.set(None);
    }

    fn translate(self) {
        self.automatic.cancel();
        let text = self.source.get_untracked().trim().to_owned();
        if self.translate.failed_read.get().is_some()
            || text.is_empty()
            || self.translate.busy.get()
            || self.translate.reading.get().is_some()
        {
            return;
        }
        if self.from.get() == self.to.get() {
            self.translate.error.set(Some("pro.error.same"));
            return;
        }
        let Some(route) = self.config.route(Tab::Translate) else {
            self.translate.error.set(Some("pro.error.instance"));
            return;
        };
        let provider = route.label.clone();
        let task = Task::Translate {
            text,
            source: self.from.get().into(),
            target: self.to.get().into(),
            deepl: route.deepl(),
        };
        self.automatic.started();
        self.translation.set(None);
        self.translate
            .run(self.owner, self.config, route, task, move |reply| {
                self.translation.set(Some((provider, reply)));
            });
    }
}

impl Ui {
    pub(in crate::shell) fn clear_chat(self) {
        if self.pro.saved.with(|v| *v)
            && let Some(revision) = self.pro.revision.with(|v| *v)
        {
            if let Err(key) = archive::clear(revision) {
                show_error(t!("pro.chat"), t!(key));
                return;
            }
            self.pro.preferences.has_saved.set(archive::has_saved());
        }
        self.pro.clear_session();
    }

    pub(super) fn cancel_tool(self, tab: Tab) {
        if tab == Tab::Translate {
            self.pro.automatic.cancel();
        }
        self.pro.job(tab).cancel();
    }

    pub(super) fn use_selection(self, tab: Tab) {
        self.show_tool(tab);
        self.extract(tab, true);
    }

    fn extract(self, tab: Tab, selection: bool) {
        self.cancel_tool(tab);
        if tab == Tab::Chat {
            self.pro.excerpt.set(None);
        } else if tab == Tab::Ocr {
            self.pro.recognized.set(String::new());
            self.pro.recognized_page.set(None);
        } else {
            self.pro.source.set(String::new());
            self.pro.source_page.set(None);
            self.pro.translation.set(None);
        }
        self.request_text(tab, selection, None);
    }

    fn request_text(self, tab: Tab, selection: bool, gesture: Option<&Value>) {
        let p = self.pro;
        let id = p.next.with(|n| {
            *n = n.wrapping_add(1);
            *n
        });
        p.job(tab).reading.set(Some(Reading {
            id,
            selection,
            auto_fill: gesture.is_some(),
            auto_translate: tab == Tab::Translate && p.config.auto_translate.get_untracked(),
        }));
        let mut request =
            json!({"id":id, "selection":selection, "ocr": tab == Tab::Ocr, "tier":p.ocr_tier()});
        if let Some(gesture) = gesture {
            request["gesture"] = gesture.clone();
        }
        self.viewport.command("proText", request);
    }

    fn show_services(self, tab: Tab) {
        if self.prepare_dialog() {
            if tab == Tab::Chat {
                self.pro.config.focus_chat();
            }
            self.pro.settings_requested.replace(Some(tab));
            self.settings.set(true);
        }
    }
}

impl Document {
    fn matches(&self, revision: Option<Revision>) -> bool {
        revision.is_some() && self.revision == revision
    }

    pub(in crate::shell) fn clear_chat(&mut self) {
        self.saved = false;
        self.turns.clear();
        self.question.clear();
        self.excerpt = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_restore_requires_the_same_open_document_and_clear_removes_drafts() {
        let mut doc = Document {
            revision: Some([3; 32]),
            saved: true,
            question: "private question".into(),
            excerpt: Some(Excerpt::default()),
            source: "translation".into(),
            ..Document::default()
        };
        assert!(doc.matches(Some([3; 32])));
        assert!(!doc.matches(Some([7; 32])));
        assert!(!doc.matches(None));
        assert!(!Document::default().matches(None));
        doc.clear_chat();
        assert!(!doc.saved && doc.question.is_empty() && doc.excerpt.is_none());
        assert_eq!(doc.source, "translation");
    }

    #[test]
    fn history_is_limited_to_the_current_service() {
        let turn = |account: &str| Turn {
            question: "What?".into(),
            excerpt: Some(Excerpt {
                page: 1,
                text: "Private".into(),
                selection: true,
            }),
            answer: "Answer".into(),
            model: "model".into(),
            account: account.into(),
        };
        let turns = [turn("first"), turn("other")];
        assert!(history(&turns, "first").is_empty());
        assert_eq!(history(&turns, "other").len(), 1);
        assert!(history(&turns, "other")[0].0.contains("Private"));
        assert_eq!(history(&vec![turn("first"); 10], "first").len(), 8);
    }
}
