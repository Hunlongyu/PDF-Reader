//! An explicit local review separates document extraction from paid requests.
//! Only one page or translation request is outstanding at a time.
use super::*;
use plan::{Identity, Memory, Plan};
use std::time::Instant;

mod cache;
mod controls;
mod parallel;
mod plan;
mod segments;
#[cfg(test)]
mod tests;

pub(super) use controls::{cache_settings, chapters, controls, pager};
pub(super) use parallel::panel as parallel_panel;

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum Mode {
    #[default]
    Single,
    Document,
    Parallel,
}

const CACHE: &str = "reader.pro.translation_cache";
const INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default, Clone, Copy, PartialEq)]
enum Scope {
    #[default]
    Pages,
    Chapter,
    All,
}

#[derive(Clone, Deserialize, PartialEq)]
pub(super) struct Chapter {
    pub(super) title: String,
    pub(super) start: usize,
    pub(super) end: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Setup,
    Reading,
    Review,
    Running,
    Pausing,
    Paused,
    Failed,
    Complete,
}

type Reply = Result<(String, bool), &'static str>;

struct Flight {
    key: Revision,
    cancel: Arc<AtomicBool>,
    reply: std::cell::RefCell<Option<Reply>>,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Draft {
    mode: Mode,
    layout: parallel::Layout,
    scope: Scope,
    range: String,
    terms: String,
    chapter: usize,
    chapters: Option<Vec<Chapter>>,
    plan: Option<Plan>,
    request: Option<Rc<Flight>>,
    warning: bool,
    error: Option<&'static str>,
    memory: Memory,
    index: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Book {
    pub(super) mode: Signal<Mode>,
    parallel: parallel::Parallel,
    scope: Signal<Scope>,
    range: Signal<String>,
    terms: Signal<String>,
    chapter: Signal<usize>,
    pub(super) chapters: Signal<Option<Vec<Chapter>>>,
    outline_id: Stored<Option<u64>>,
    plan: Stored<Option<Plan>>,
    memory: Stored<Memory>,
    index: Signal<usize>,
    stage: Signal<Stage>,
    progress: Signal<usize>,
    error: Signal<Option<&'static str>>,
    warning: Signal<bool>,
    save: Signal<bool>,
    clearing: Signal<bool>,
    page: Stored<Option<(ElementRef, u64)>>,
    // Timers and page reads never survive a tab switch. A submitted request
    // may complete in its original tab, but cannot advance a suspended queue.
    epoch: Stored<u64>,
    request: Stored<Option<Rc<Flight>>>,
    writer: Stored<Arc<AtomicBool>>,
    workers: Signal<usize>,
    started: Stored<Option<Instant>>,
}

impl Book {
    pub(super) fn new() -> Self {
        Self::with_cache(
            !crate::perf::isolated() && Storage::get_item(CACHE).as_deref() == Some("true"),
        )
    }

    fn with_cache(save: bool) -> Self {
        Self {
            mode: signal(Mode::Single),
            parallel: parallel::Parallel::new(),
            scope: signal(Scope::Pages),
            range: signal(String::new()),
            terms: signal(String::new()),
            chapter: signal(0),
            chapters: signal(None),
            outline_id: stored(None),
            plan: stored(None),
            memory: stored(Memory::default()),
            index: signal(0),
            stage: signal(Stage::Setup),
            progress: signal(0),
            error: signal(None),
            warning: signal(false),
            save: signal(save),
            clearing: signal(false),
            page: stored(None),
            epoch: stored(0),
            request: stored(None),
            writer: stored(Arc::new(AtomicBool::new(true))),
            workers: signal(0),
            started: stored(None),
        }
    }

    pub(super) fn reading(self) -> bool {
        self.stage.get() == Stage::Reading
    }

    pub(super) fn request_chapters(self, ui: Ui) {
        if self.chapters.with_untracked(Option::is_none) && self.outline_id.get().is_none() {
            let id = ui.pro.next_id();
            self.outline_id.replace(Some(id));
            ui.viewport.command("translationChapters", json!(id));
        }
    }

    fn interrupt(self) {
        self.epoch.with(|v| *v = v.wrapping_add(1));
        self.request.replace(None);
        if let Some((viewport, id)) = self.page.replace(None) {
            viewport.command("cancelTranslationPage", json!(id));
        }
    }

    pub(super) fn reset(self) {
        self.interrupt();
        self.plan.replace(None);
        self.index.set(0);
        self.progress.set(0);
        self.error.set(None);
        self.warning.set(false);
        self.stage.set(Stage::Setup);
    }

    pub(super) fn pause(self) {
        self.parallel.stop();
        match self.stage.get_untracked() {
            Stage::Reading => self.reset(),
            Stage::Running if self.request.with(|r| r.is_some()) => self.stage.set(Stage::Pausing),
            Stage::Running => {
                self.interrupt();
                self.stage.set(Stage::Paused);
            }
            _ => {}
        }
    }

    pub(super) fn snapshot(self) -> Draft {
        self.parallel.hide();
        let request = self.request.replace(None);
        self.interrupt();
        let plan = self.plan.replace(None).filter(|p| p.read == p.pages.len());
        Draft {
            mode: self.mode.get_untracked(),
            layout: self.parallel.layout.get_untracked(),
            scope: self.scope.get_untracked(),
            range: self.range.get_untracked(),
            terms: self.terms.get_untracked(),
            chapter: self.chapter.get_untracked(),
            chapters: self.chapters.get_untracked(),
            plan,
            request,
            warning: self.warning.get_untracked(),
            error: self.error.get_untracked(),
            memory: self.memory.replace(Memory::default()),
            index: self.index.get_untracked(),
        }
    }

    pub(super) fn restore(self, p: Workspace, draft: Draft) {
        self.restore_if(draft, |id| {
            p.from.get_untracked() == id.from
                && p.to.get_untracked() == id.to
                && p.installed_tier() == id.tier
                && p.config
                    .route(Tab::Translate)
                    .is_some_and(|r| r.service_id(p.config) == id.route)
        });
    }

    fn restore_if(self, draft: Draft, compatible: impl FnOnce(&Identity) -> bool) {
        self.reset();
        self.outline_id.replace(None);
        self.parallel.hide();
        self.parallel.layout.set(draft.layout);
        self.mode.set(draft.mode);
        self.scope.set(draft.scope);
        self.range.set(draft.range);
        self.terms.set(draft.terms);
        self.chapter.set(draft.chapter);
        self.chapters.set(draft.chapters);
        self.memory.replace(draft.memory);
        if let Some(plan) = draft.plan {
            if !compatible(&plan.identity) {
                self.error.set(Some("pro.book.changed"));
                return;
            }
            let stage = if plan.current().is_none() {
                Stage::Complete
            } else if draft.request.is_some() {
                Stage::Pausing
            } else if draft.error.is_some() {
                Stage::Failed
            } else {
                Stage::Review
            };
            self.warning.set(draft.warning);
            self.error.set(draft.error);
            self.index.set(draft.index);
            self.progress.set(plan.done);
            self.plan.replace(Some(plan));
            self.stage.set(stage);
            if let Some(request) = draft.request {
                self.request.replace(Some(request.clone()));
                self.deliver(&request);
            }
        }
    }

    fn pages(self, count: usize) -> Result<Vec<usize>, &'static str> {
        let invalid = "pro.fulltext.invalid";
        let pages = match self.scope.get_untracked() {
            Scope::Pages => self
                .range
                .with_untracked(|s| fulltext::page_numbers(s, count))
                .ok_or(invalid)?,
            Scope::All if count <= plan::MAX_PAGES => (0..count).collect(),
            Scope::All => return Err("pro.book.limit"),
            Scope::Chapter => self
                .chapters
                .with_untracked(|entries| {
                    let c = entries.as_ref()?.get(self.chapter.get_untracked())?;
                    (c.start <= c.end && c.end < count && c.end - c.start < plan::MAX_PAGES)
                        .then(|| (c.start..=c.end).collect())
                })
                .ok_or(invalid)?,
        };
        if pages.is_empty() {
            Err(invalid)
        } else if pages.len() > plan::MAX_PAGES {
            Err("pro.book.limit")
        } else {
            Ok(pages)
        }
    }

    fn identity(ui: Ui, route: &config::Route) -> Result<Identity, &'static str> {
        let doc = ui
            .state
            .with_untracked(|s| s.fingerprint.filter(|_| !s.identifying && s.count > 0))
            .ok_or("pro.identity.failed")?;
        let p = ui.pro;
        let from = p.from.get_untracked();
        let to = p.to.get_untracked();
        if from == to {
            return Err("pro.error.same");
        }
        Ok(Identity {
            doc,
            from,
            to,
            route: route.service_id(p.config),
            tier: p.installed_tier(),
        })
    }

    fn prepare(self, ui: Ui) -> Result<(), &'static str> {
        if self.stage.get_untracked() != Stage::Setup || self.clearing.get_untracked() {
            return Ok(());
        }
        let route = ui
            .pro
            .config
            .route(Tab::Translate)
            .ok_or("pro.error.instance")?;
        let id = Self::identity(ui, &route)?;
        let pages = self.pages(ui.state.with_untracked(|s| s.count))?;
        let terms = self.terms.with_untracked(|s| segments::parse(s))?;
        let doc = id.doc;
        self.reset();
        self.plan
            .replace(Some(Plan::new(id, route.label, pages, terms)));
        self.stage.set(Stage::Reading);
        if !self.save.get_untracked() {
            self.read_next(ui);
            return Ok(());
        }
        let epoch = self.epoch.get();
        let path = storage_mode::translation_dir();
        ui.pro.owner.run(|| {
            spawn(async move {
                let disk = blocking(move || cache::load(&path?, doc).ok())
                    .await
                    .ok()
                    .flatten();
                if self.epoch.get() != epoch {
                    return;
                }
                match disk {
                    Some(answers) => self.memory.with(|m| m.merge(answers)),
                    None => self.warning.set(true),
                }
                self.read_next(ui);
            })
        });
        Ok(())
    }

    fn read_next(self, ui: Ui) {
        let next = self.plan.with(|plan| {
            let p = plan.as_ref()?;
            Some((*p.pages.get(p.read)?, p.identity.tier))
        });
        if let Some((page, tier)) = next {
            let id = ui.pro.next_id();
            self.page.replace(Some((ui.viewport, id)));
            ui.viewport
                .command("translationPage", json!([id, page, tier]));
        } else {
            self.progress.set(0);
            let (any, pending) = self.plan.with(|p| {
                p.as_ref().map_or((false, false), |p| {
                    self.memory.with(|m| p.reclaim(m));
                    (p.outputs() > 0, p.current().is_some())
                })
            });
            if !any {
                self.reset();
                self.error.set(Some("pro.book.empty"));
            } else {
                self.stage.set(if pending {
                    Stage::Review
                } else {
                    Stage::Complete
                });
            }
        }
    }

    fn check_page(data: &Value) -> Result<usize, &'static str> {
        match data["error"].as_str() {
            Some("") => {}
            Some("pdf.no_copy") => return Err("pro.error.permission"),
            Some("pro.ocr.missing") => return Err("pro.ocr.missing"),
            Some("pro.ocr.invalid") => return Err("pro.ocr.invalid"),
            Some("pro.ocr.failed") => return Err("pro.ocr.failed"),
            Some("pdf.selection_limit") => return Err("pro.book.limit"),
            _ => return Err("pro.error.failed"),
        }
        Ok(data["page"].as_u64().ok_or("pro.error.failed")? as usize)
    }

    fn accept_page(self, data: &Value) -> Result<usize, &'static str> {
        let page = Self::check_page(data)?;
        let text = data["text"].as_str().ok_or("pro.error.failed")?;
        let partial = data["partial"].as_bool().unwrap_or(false);
        self.plan.with(|p| {
            let p = p.as_mut().ok_or("pro.error.failed")?;
            self.memory.with(|m| p.add(m, page, text, partial))?;
            Ok(p.read)
        })
    }

    pub(super) fn review_shared_answers(self) {
        if !matches!(
            self.stage.get_untracked(),
            Stage::Review | Stage::Failed | Stage::Paused
        ) {
            return;
        }
        let changed = self.plan.with(|p| {
            let p = p.as_mut()?;
            self.memory
                .with(|m| p.reuse_new_answers(m))
                .then(|| p.current().is_none())
        });
        if let Some(complete) = changed {
            self.error.set(None);
            self.stage.set(if complete {
                Stage::Complete
            } else {
                Stage::Review
            });
        }
    }

    fn start(self, ui: Ui) {
        self.review_shared_answers();
        if !matches!(
            self.stage.get_untracked(),
            Stage::Review | Stage::Failed | Stage::Paused
        ) || self.workers.get_untracked() > 0
        {
            return;
        }
        self.error.set(None);
        self.stage.set(Stage::Running);
        self.schedule(ui);
    }

    fn schedule(self, ui: Ui) {
        let delay = self
            .started
            .get()
            .map_or(Duration::ZERO, |t| INTERVAL.saturating_sub(t.elapsed()));
        let epoch = self.epoch.get();
        ui.pro.owner.run(|| {
            set_timeout(delay, move || {
                if self.epoch.get() == epoch
                    && self.stage.get_untracked() == Stage::Running
                    && let Err(key) = self.dispatch(ui)
                {
                    self.reset();
                    self.error.set(Some(key));
                }
            })
        });
    }

    fn dispatch(self, ui: Ui) -> Result<(), &'static str> {
        let p = ui.pro;
        let route = p.config.route(Tab::Translate).ok_or("pro.error.instance")?;
        let identity = Self::identity(ui, &route)?;
        let (key, segment) = self
            .plan
            .with(|plan| {
                let current = plan
                    .as_ref()
                    .filter(|plan| plan.identity == identity)?
                    .current()?;
                Some((current.key, current.segment.clone()))
            })
            .ok_or("pro.book.changed")?;
        let task = Task::Translate {
            text: segment.request().to_owned(),
            source: identity.from.into(),
            target: identity.to.into(),
            deepl: route.deepl(),
        };
        let service = p.config.service(route);
        let save = self.save.get_untracked();
        let dir = storage_mode::translation_dir();
        let writer = self.writer.get();
        let state = Rc::new(Flight {
            key,
            cancel: Arc::default(),
            reply: Default::default(),
        });
        let cancel = state.cancel.clone();
        let handle = Rc::downgrade(&state);
        self.request.replace(Some(state));
        self.workers.update(|v| *v += 1);
        self.started.replace(Some(Instant::now()));
        p.owner.run(|| {
            spawn(async move {
                let reply = blocking(move || {
                    let service = service()?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("pro.error.cancelled");
                    }
                    let reply = pro_service::run(service, task, &cancel)?;
                    let text = segment.restore(&reply)?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("pro.error.cancelled");
                    }
                    let saved = !save
                        || !writer.load(Ordering::Acquire)
                        || dir.is_some_and(|root| {
                            cache::save(&root, identity.doc, key, &text).is_ok()
                        });
                    Ok((text, saved))
                })
                .await
                .unwrap_or(Err("pro.error.service"));
                self.workers.update(|v| *v -= 1);
                if let Some(state) = handle.upgrade() {
                    state.reply.replace(Some(reply));
                    let active = self
                        .request
                        .with(|r| r.as_ref().is_some_and(|v| Rc::ptr_eq(v, &state)));
                    if self.deliver(&state) {
                        self.schedule(ui);
                    } else if active && self.stage.get_untracked() == Stage::Complete {
                        ui.task_finished(Tab::Translate);
                    }
                }
            })
        });
        Ok(())
    }

    fn deliver(self, state: &Rc<Flight>) -> bool {
        if !self
            .request
            .with(|v| v.as_ref().is_some_and(|r| Rc::ptr_eq(r, state)))
        {
            return false;
        }
        let Some(reply) = state.reply.take() else {
            return false;
        };
        self.request.replace(None);
        let result = reply.and_then(|(text, saved)| {
            if !saved {
                self.warning.set(true)
            }
            self.plan.with(|p| {
                let p = p.as_mut().ok_or("pro.error.failed")?;
                self.memory.with(|m| p.accept(m, state.key, text))?;
                Ok((p.done, p.current().is_none()))
            })
        });
        match result {
            Ok((done, complete)) => {
                self.progress.set(done);
                self.parallel.answers_changed();
                if complete {
                    self.stage.set(Stage::Complete);
                } else if self.stage.get_untracked() == Stage::Pausing {
                    self.stage.set(Stage::Paused);
                } else if self.stage.get_untracked() == Stage::Running {
                    return true;
                }
            }
            Err(key) => {
                self.error.set(Some(key));
                self.stage.set(Stage::Failed);
            }
        }
        false
    }
}

impl Ui {
    pub(in crate::shell) fn translation_page(self, data: &Value) {
        if self.pro.summary.receive(self, data) {
            return;
        }
        let b = self.pro.book;
        if b.parallel.receive(self, data) {
            return;
        }
        if !b
            .page
            .with(|p| p.is_some_and(|(_, id)| Some(id) == data["id"].as_u64()))
        {
            return;
        }
        b.page.replace(None);
        match b.accept_page(data) {
            Ok(read) => {
                b.progress.set(read);
                b.read_next(self);
            }
            Err(key) => {
                b.reset();
                b.error.set(Some(key));
            }
        }
    }

    pub(in crate::shell) fn translation_chapters(self, data: &Value) {
        let b = self.pro.book;
        if let Some(id) = b.outline_id.get()
            && Some(id) == data["id"].as_u64()
        {
            b.outline_id.replace(None);
            b.chapters.set(Some(
                Vec::<Chapter>::deserialize(&data["chapters"]).unwrap_or_default(),
            ));
        }
    }
}
