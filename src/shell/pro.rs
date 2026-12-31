//! Document-scoped tools. Automatic translation is opt-in and only runs in the visible panel.
use super::*;
use crate::pro_service::{self, Task};
use crate::protocol::Passage;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

mod archive;
mod automatic;
mod batches;
mod book;
mod chat_settings;
mod config;
mod fulltext;
mod markdown;
mod notifications;
mod ocr;
mod offsets;
mod proxy_settings;
mod summary;
#[cfg(feature = "bench-stages")]
mod switch_bench;
mod view;
use super::panel::Tab;
use automatic::Automatic;
use config::Config;
pub(super) use config::{ai_settings, translation_settings};
pub(super) use ocr::{cache_enabled, ocr_panel, ocr_settings};
pub(super) use proxy_settings::proxy_settings;
pub(super) use view::{chat, translation};

type Revision = [u8; 32];

#[derive(Default, Copy, Clone, PartialEq)]
enum AiMode {
    #[default]
    Chat,
    Summary,
}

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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Passage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped: Option<usize>,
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
    models: Option<config::PanelModels>,
    offsets: offsets::Offsets,
    chat: SuspendedJob,
    translate: SuspendedJob,
    recognition: SuspendedJob,
    whole: bool,
    page_range: String,
    saved: bool,
    turns: Vec<Turn>,
    question: String,
    excerpt: Option<Excerpt>,
    source: String,
    source_page: Option<usize>,
    languages: Option<(&'static str, &'static str)>,
    translation: Option<(String, String)>,
    book: book::Draft,
    summary: summary::Draft,
    ai_mode: AiMode,
    recognized: String,
    recognized_source: Option<(usize, crate::ocr::Tier)>,
}

#[derive(Clone, Copy, PartialEq)]
struct Reading {
    id: u64,
    selection: bool,
    auto_fill: bool,
    auto_translate: bool,
}

// A submitted request belongs to one open document. The foreground job or
// that document's snapshot owns it. Timers and workers only hold weak handles.
type Completion = Result<Box<dyn FnOnce()>, &'static str>;

#[derive(Default)]
struct RequestState {
    cancel: Arc<AtomicBool>,
    stream: Option<Arc<Mutex<String>>>,
    finished: std::cell::RefCell<Option<Completion>>,
}

impl Drop for RequestState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct SuspendedJob {
    request: Option<Rc<RequestState>>,
    partial: String,
    error: Option<&'static str>,
    failed_read: Option<bool>,
}

#[derive(Clone, Copy)]
struct Job {
    lookup: Stored<Option<fulltext::Pending>>,
    progress: Signal<Option<(usize, usize)>>,
    pending: Stored<Option<Rc<RequestState>>>,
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
            lookup: stored(None),
            progress: signal(None),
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
        if let Some(lookup) = self.lookup.replace(None) {
            lookup.cancel();
        }
        self.progress.set(None);
        self.pending.replace(None);
        self.busy.set(false);
        self.reading.set(None);
        self.failed_read.set(None);
        self.error.set(None);
    }

    fn cancel(self) {
        self.stop();
        self.partial.set(String::new());
    }

    fn suspend(self) -> SuspendedJob {
        // Local extraction uses the single active PDF worker. Never restart
        // a send, selection read or automatic translation on another PDF.
        let interrupted = self.progress.get_untracked().is_some()
            || self
                .reading
                .get_untracked()
                .is_some_and(|read| !read.auto_fill);
        SuspendedJob {
            request: self.pending.replace(None),
            partial: self.partial.get_untracked(),
            error: if interrupted {
                Some("pro.error.cancelled")
            } else {
                self.error.get_untracked()
            },
            failed_read: self.failed_read.get_untracked(),
        }
    }

    fn resume(self, saved: SuspendedJob) {
        self.partial.set(saved.partial);
        self.error.set(saved.error);
        self.failed_read.set(saved.failed_read);
        if let Some(request) = saved.request {
            self.busy.set(true);
            self.pending.replace(Some(request.clone()));
            self.deliver(&request);
        }
    }

    fn current(self, request: &Rc<RequestState>) -> bool {
        self.pending
            .try_with(|pending| pending.as_ref().is_some_and(|r| Rc::ptr_eq(r, request)))
            == Some(true)
    }

    fn deliver(self, request: &Rc<RequestState>) {
        if !self.current(request) {
            return;
        }
        if let Some(buffer) = &request.stream {
            self.flush(buffer);
        }
        let Some(reply) = request.finished.take() else {
            return;
        };
        self.pending.replace(None);
        self.busy.set(false);
        match reply {
            Ok(success) => {
                self.partial.set(String::new());
                success();
            }
            Err(key) => self.error.set(Some(key)),
        }
    }

    fn flush(self, buffer: &Mutex<String>) {
        let delta = std::mem::take(&mut *buffer.lock().unwrap());
        if !delta.is_empty() {
            self.partial.update(|s| s.push_str(&delta));
        }
    }

    // Batch token notifications so a long response doesn't force layout for
    // every token. Only the current job may touch this document's composer.
    fn poll(self, pending: std::rc::Weak<RequestState>) {
        set_timeout(Duration::from_millis(60), move || {
            let Some(request) = pending.upgrade() else {
                return;
            };
            if request.finished.borrow().is_some() {
                return;
            }
            if self.current(&request)
                && let Some(buffer) = &request.stream
            {
                self.flush(buffer);
            }
            self.poll(pending);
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
        let state = Rc::new(RequestState {
            stream: matches!(request, Task::Chat { .. }).then(Default::default),
            cancel: Arc::default(),
            finished: Default::default(),
        });
        let pending = Rc::downgrade(&state);
        let worker = state.cancel.clone();
        let output = state.stream.clone();
        self.pending.replace(Some(state));
        self.busy.set(true);
        self.workers.update(|n| *n += 1);
        let service = config.service(route);
        // A panel can unmount while a request is pending. The reader owns
        // the completion, and a cancelled job may never publish its result.
        owner.run(|| {
            if output.is_some() {
                self.poll(pending.clone());
            }
            spawn(async move {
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
                if let Some(state) = pending.upgrade() {
                    let completion: Completion =
                        reply.map(|s| Box::new(move || success(s)) as Box<dyn FnOnce()>);
                    state.finished.replace(Some(completion));
                    self.deliver(&state);
                }
            });
        });
    }
}

#[derive(Clone, Copy)]
pub(super) struct Workspace {
    #[cfg(feature = "bench-stages")]
    probe: Stored<Option<switch_bench::Probe>>,
    owner: Owner,
    config: Config,
    proxy: proxy_settings::Settings,
    preferences: chat_settings::Preferences,
    deferred: Stored<Option<Document>>,
    pub(super) restoring: Signal<bool>,
    pending_selection: Stored<Option<Tab>>,
    revision: Stored<Option<Revision>>,
    saved: Stored<bool>,
    pub(super) settings_requested: Stored<Option<Tab>>,
    next: Stored<u64>,
    chat: Job,
    translate: Job,
    book: book::Book,
    summary: summary::Summary,
    ai_mode: Signal<AiMode>,
    recognition: Job,
    region: Signal<Option<u64>>,
    recognized: Signal<String>,
    recognized_source: Signal<Option<(usize, crate::ocr::Tier)>>,
    models: ocr::Models,
    notices: notifications::Notices,
    pub(super) search_scans: Signal<bool>,
    automatic: Automatic,
    turns: Signal<Vec<Turn>>,
    whole: Signal<bool>,
    page_range: Signal<String>,
    question: Signal<String>,
    excerpt: Signal<Option<Excerpt>>,
    source: Signal<String>,
    source_page: Signal<Option<usize>>,
    from: Signal<&'static str>,
    to: Signal<&'static str>,
    translation: Signal<Option<(String, String)>>,
    offsets: Stored<offsets::Offsets>,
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
        Self {
            #[cfg(feature = "bench-stages")]
            probe: stored(None),
            owner: Owner::current(),
            config: Config::new(proxy.current),
            proxy,
            preferences: chat_settings::Preferences::new(),
            deferred: stored(None),
            restoring: signal(false),
            pending_selection: stored(None),
            revision: stored(None),
            saved: stored(false),
            settings_requested: stored(None),
            next: stored(0),
            chat: Job::new(),
            translate: Job::new(),
            book: book::Book::new(),
            summary: summary::Summary::new(),
            ai_mode: signal(AiMode::Chat),
            recognition: Job::new(),
            region: signal(None),
            recognized: signal(String::new()),
            recognized_source: signal(None),
            models: ocr::Models::new(),
            notices: notifications::Notices::new(),
            search_scans: signal(false),
            automatic: Automatic::new(),
            turns: signal(Vec::new()),
            whole: signal(false),
            page_range: signal(String::new()),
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
            offsets: stored(offsets::Offsets::default()),
        }
    }

    pub(super) fn refresh(self, replaced: bool) {
        self.book.restore(self, book::Draft::default());
        self.summary.restore(summary::Draft::default());
        self.ai_mode.set(AiMode::Chat);
        self.pending_selection.replace(None);
        self.region.set(None);
        self.recognition.cancel();
        self.recognized.set(String::new());
        self.recognized_source.set(None);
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

    pub(super) fn snapshot(self, tools: &[Tab]) -> Document {
        if let Some(waiting) = self.deferred.replace(None) {
            return waiting;
        }
        Document {
            revision: self.revision.with(|v| *v),
            models: Some(self.config.snapshot(tools)),
            offsets: self.offsets.get(),
            chat: self.chat.suspend(),
            translate: self.translate.suspend(),
            book: self.book.snapshot(),
            summary: self.summary.snapshot(),
            ai_mode: self.ai_mode.get_untracked(),
            recognition: self.recognition.suspend(),
            whole: self.whole.get_untracked(),
            page_range: self.page_range.get_untracked(),
            saved: self.saved.with(|v| *v),
            turns: self.turns.get_untracked(),
            question: self.question.get_untracked(),
            excerpt: self.excerpt.get_untracked(),
            source: self.source.get_untracked(),
            source_page: self.source_page.get_untracked(),
            languages: Some((self.from.get_untracked(), self.to.get_untracked())),
            translation: self.translation.get_untracked(),
            recognized: self.recognized.get_untracked(),
            recognized_source: self.recognized_source.get_untracked(),
        }
    }

    // A tab path alone doesn't identify a file. Wait until the worker has
    // opened (and, if necessary, unlocked) it before restoring any excerpts.
    pub(super) fn switch_to(self, doc: Document) {
        self.pending_selection.replace(None);
        self.region.set(None);
        self.restoring.set(doc.revision.is_some());
        self.deferred.replace(doc.revision.map(|_| doc));
        self.restore(Document::default());
    }

    pub(super) fn opened(self, ui: Ui, revision: Option<Revision>) {
        if let Some(doc) = self.deferred.replace(None) {
            if doc.matches(revision) {
                self.restore(doc);
            }
        } else if self.revision.with(|v| v.is_some() && *v != revision) {
            self.restore(Document::default());
        }
        self.revision.replace(revision);
        ui.resume_notice();
        if self.restoring.get_untracked() {
            self.restoring.set(false);
            if let Some(tab) = self.pending_selection.replace(None) {
                ui.extract(tab, true);
            }
        }
    }

    fn restore(self, doc: Document) {
        self.config.restore(doc.models);
        self.offsets.replace(doc.offsets);
        self.revision.replace(doc.revision);
        self.saved.replace(doc.saved);
        self.recognition.cancel();
        self.recognized.set(doc.recognized);
        self.recognized_source.set(doc.recognized_source);
        self.chat.cancel();
        self.automatic.cancel();
        self.translate.cancel();
        self.turns.set(doc.turns);
        self.whole.set(doc.whole);
        self.page_range.set(doc.page_range);
        self.question.set(doc.question);
        self.excerpt.set(doc.excerpt);
        self.source.set(doc.source);
        self.source_page.set(doc.source_page);
        if let Some((from, to)) = doc.languages {
            self.from.set(from);
            self.to.set(to);
        }
        self.translation.set(doc.translation);
        self.chat.resume(doc.chat);
        self.translate.resume(doc.translate);
        self.book.restore(self, doc.book);
        self.summary.restore(doc.summary);
        self.ai_mode.set(doc.ai_mode);
        self.recognition.resume(doc.recognition);
    }

    fn next_id(self) -> u64 {
        self.next.with(|n| {
            *n = n.wrapping_add(1);
            *n
        })
    }

    fn job(self, tab: Tab) -> Job {
        match tab {
            Tab::Chat => self.chat,
            Tab::Translate => self.translate,
            Tab::Ocr => self.recognition,
            Tab::Search | Tab::Properties | Tab::Print | Tab::Bookmarks => unreachable!(),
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
                    p.models.unavailable(self, error);
                }
                if read.auto_fill {
                    p.automatic.cancel();
                    job.cancel();
                }
                job.failed_read.set(Some(selection));
                job.error.set(error);
            } else if tab == Tab::Ocr {
                p.recognized.set(text.to_owned());
                p.recognized_source.set(Some((page, p.ocr_tier())));
                self.task_finished(Tab::Ocr);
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
        if ui.state.with_untracked(|s| {
            s.count == 0 || s.identifying && self.preferences.remember.get_untracked()
        }) || self.chat.failed_read.get().is_some()
            || question.is_empty()
            || self.chat.busy.get()
            || self.chat.workers.get_untracked() >= 2
            || self.chat.reading.get().is_some()
        {
            return;
        }
        if question
            .chars()
            .nth(crate::protocol::MAX_PRO_TEXT_CHARS)
            .is_some()
        {
            self.chat.error.set(Some("pro.error.limit"));
            return;
        }
        let Some(route) = self.config.route(Tab::Chat) else {
            self.chat.error.set(Some("pro.error.instance"));
            return;
        };
        if self.whole.get_untracked() {
            self.retrieve(ui, question, route);
            return;
        }
        self.ask(
            ui,
            question,
            route,
            Vec::new(),
            0,
            self.preferences.document(ui),
        );
    }

    fn ask(
        self,
        ui: Ui,
        question: String,
        route: config::Route,
        sources: Vec<Passage>,
        skipped: usize,
        save_to: Option<Revision>,
    ) {
        let excerpt = self.excerpt.get_untracked();
        let account = route.conversation(self.config);
        let task = Task::Chat {
            history: self.turns.with_untracked(|turns| history(turns, &account)),
            question: question.clone(),
            context: if sources.is_empty() {
                excerpt
                    .as_ref()
                    .map_or_else(String::new, |e| e.text.clone())
            } else {
                fulltext::context(&sources, skipped)
            },
            chinese: i18n::display_locale().language() == "zh",
        };
        let model = route.label.clone();
        self.chat
            .run(self.owner, self.config, route, task, move |answer| {
                let turn = Turn {
                    question,
                    answer,
                    excerpt,
                    sources,
                    skipped: (skipped > 0).then_some(skipped),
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
        self.offsets.with(|o| o.clear_chat());
        self.whole.set(false);
        self.page_range.set(String::new());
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
            self.panel.clear_suspended_chats(Some(revision));
        }
        self.pro.clear_session();
        self.send("clearPassage");
    }

    pub(super) fn cancel_tool(self, tab: Tab) {
        if tab == Tab::Chat {
            self.pro.summary.pause();
        }
        if self.pro.pending_selection.get() == Some(tab) {
            self.pro.pending_selection.replace(None);
        }
        if tab == Tab::Translate {
            self.pro.automatic.cancel();
            self.pro.book.pause();
        }
        if tab == Tab::Ocr {
            self.cancel_ocr_region();
        }
        self.pro.job(tab).cancel();
    }

    pub(super) fn use_selection(self, tab: Tab) {
        self.show_tool(tab);
        if self.pro.restoring.get_untracked() {
            self.pro.pending_selection.replace(Some(tab));
        } else {
            self.extract(tab, true);
        }
    }

    fn extract(self, tab: Tab, selection: bool) {
        self.cancel_tool(tab);
        if tab == Tab::Translate {
            self.pro.book.mode.set(book::Mode::Single);
        }
        if tab == Tab::Chat {
            self.pro.ai_mode.set(AiMode::Chat);
            self.pro.whole.set(false);
            self.pro.page_range.set(String::new());
            self.pro.excerpt.set(None);
        } else if tab == Tab::Ocr {
            self.pro.recognized.set(String::new());
            self.pro.recognized_source.set(None);
        } else {
            self.pro.source.set(String::new());
            self.pro.source_page.set(None);
            self.pro.translation.set(None);
        }
        self.request_text(tab, selection, None);
    }

    fn request_text(self, tab: Tab, selection: bool, gesture: Option<&Value>) {
        let p = self.pro;
        let id = p.next_id();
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
    pub(in crate::shell) fn clear_if_matching(&mut self, only: Option<Revision>) {
        if only.is_none() || self.matches(only) {
            self.clear_chat();
        }
    }

    fn matches(&self, revision: Option<Revision>) -> bool {
        revision.is_some() && self.revision == revision
    }

    pub(in crate::shell) fn clear_chat(&mut self) {
        self.offsets.clear_chat();
        self.chat = SuspendedJob::default();
        self.whole = false;
        self.page_range.clear();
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
    fn response_arriving_on_another_tab_is_delivered_once_to_its_owner() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, (job, delivered)) = nsh_core::element::create_root(|| (Job::new(), signal(0)));
        let first = Rc::new(RequestState::default());
        job.pending.replace(Some(first.clone()));
        job.busy.set(true);
        job.partial.set("partial A".into());
        let a = job.suspend();
        job.cancel();
        let second = Rc::new(RequestState::default());
        job.pending.replace(Some(second.clone()));
        job.busy.set(true);
        job.partial.set("partial B".into());
        first
            .finished
            .replace(Some(Ok(Box::new(move || delivered.update(|n| *n += 1)))));
        job.deliver(&first);
        assert_eq!(delivered.get_untracked(), 0);
        assert_eq!(job.partial.get_untracked(), "partial B");
        assert!(job.current(&second));
        let b = job.suspend();
        job.cancel();
        job.resume(a);
        job.deliver(&first);
        assert_eq!(delivered.get_untracked(), 1);
        assert!(!job.busy.get_untracked());
        assert!(job.partial.get_untracked().is_empty());
        job.resume(b);
        assert!(job.busy.get_untracked());
        assert_eq!(job.partial.get_untracked(), "partial B");
        assert!(job.current(&second));
        owner.dispose();
    }

    #[test]
    fn closing_a_suspended_document_signals_cancellation_and_discards_late_output() {
        let request = Rc::new(RequestState::default());
        let worker = request.cancel.clone();
        let pending = Rc::downgrade(&request);
        let mut doc = Document::default();
        doc.chat.request = Some(request);
        assert!(!worker.load(Ordering::Acquire));
        doc.clear_chat();
        assert!(worker.load(Ordering::Acquire));
        assert!(pending.upgrade().is_none());
    }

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
        doc.clear_if_matching(Some([7; 32]));
        assert!(doc.saved && !doc.question.is_empty());
        doc.clear_if_matching(Some([3; 32]));
        assert!(!doc.saved && doc.question.is_empty() && doc.excerpt.is_none());
        assert_eq!(doc.source, "translation");
    }

    #[test]
    fn history_is_limited_to_the_current_service() {
        let turn = |account: &str| Turn {
            question: "What?".into(),
            sources: Vec::new(),
            skipped: None,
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
