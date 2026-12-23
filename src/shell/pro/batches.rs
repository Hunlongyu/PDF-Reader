//! Document-scoped scheduler for summary requests. Reading pages never
//! grants permission to send them. Hidden tools cannot advance a queue.
use super::*;
use std::time::Instant;

pub(super) fn span(first: usize, last: usize) -> String {
    if first == last {
        (first + 1).to_string()
    } else {
        format!("{}–{}", first + 1, last + 1)
    }
}

pub(super) fn ranges(pages: &[usize]) -> String {
    let mut spans = vec![];
    let mut rest = pages;
    while let Some((&first, tail)) = rest.split_first() {
        rest = tail;
        let mut last = first;
        while rest.first() == Some(&(last + 1)) {
            last += 1;
            rest = &rest[1..];
        }
        spans.push(span(first, last));
    }
    spans.join(", ")
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum Stage {
    #[default]
    Setup,
    Reading,
    Review,
    Running,
    Paused,
    Complete,
}

#[derive(PartialEq)]
pub(super) struct Identity {
    pub(super) doc: Revision,
    pub(super) route: String,
    pub(super) tier: Option<crate::ocr::Tier>,
    pub(super) chinese: bool,
}

impl Identity {
    pub(super) fn current(ui: Ui, route: &config::Route) -> Result<Self, &'static str> {
        let doc = ui
            .state
            .with_untracked(|s| s.fingerprint.filter(|_| !s.identifying && s.count > 0))
            .ok_or("pro.identity.failed")?;
        Ok(Self {
            doc,
            route: route.service_id(ui.pro.config),
            tier: ui.pro.installed_tier(),
            chinese: i18n::display_locale().language() == "zh",
        })
    }
}

struct Request(Arc<AtomicBool>);

impl Drop for Request {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Run {
    pub(super) stage: Signal<Stage>,
    pub(super) error: Signal<Option<&'static str>>,
    pub(super) progress: Signal<usize>,
    page: Stored<Option<(ElementRef, u64)>>,
    epoch: Stored<u64>,
    request: Stored<Option<Request>>,
    pub(super) busy: Signal<bool>,
    started: Stored<Option<Instant>>,
}

impl Run {
    pub(super) fn new() -> Self {
        Self {
            stage: signal(Stage::Setup),
            progress: signal(0),
            error: signal(None),
            page: stored(None),
            epoch: stored(0),
            request: stored(None),
            busy: signal(false),
            started: stored(None),
        }
    }

    pub(super) fn interrupt(self) {
        self.epoch.with(|v| *v = v.wrapping_add(1));
        self.request.replace(None);
        if let Some((viewport, id)) = self.page.replace(None) {
            viewport.command("cancelTranslationPage", json!(id));
        }
    }

    pub(super) fn reset(self) {
        self.interrupt();
        self.error.set(None);
        self.progress.set(0);
        self.stage.set(Stage::Setup);
    }

    pub(super) fn read(self, ui: Ui, page: usize, tier: Option<crate::ocr::Tier>) {
        let id = ui.pro.next_id();
        self.page.replace(Some((ui.viewport, id)));
        ui.viewport
            .command("translationPage", json!([id, page, tier, true]));
    }

    pub(super) fn take(self, data: &Value) -> bool {
        if !self
            .page
            .with(|p| p.is_some_and(|(_, id)| Some(id) == data["id"].as_u64()))
        {
            return false;
        }
        self.page.replace(None);
        true
    }

    pub(super) fn pause(self) {
        if self.stage.get_untracked() == Stage::Running {
            self.interrupt();
            self.stage.set(Stage::Paused);
        }
    }

    pub(super) fn visible(self, ui: Ui) -> bool {
        !ui.settings.get()
            && !ui.home.get()
            && ui.pro.ai_mode.get() == AiMode::Summary
            && ui.panel.active() == Some(Tab::Chat)
            && panel::tool_ready(ui)
            && ui.state.with(|s| s.panel_width > 0 && !s.results_open)
    }

    pub(super) fn confirm(self, ui: Ui) {
        if matches!(self.stage.get_untracked(), Stage::Review | Stage::Paused)
            && !self.busy.get_untracked()
            && self.visible(ui)
        {
            self.error.set(None);
            self.stage.set(Stage::Running);
            self.schedule(ui);
        }
    }

    fn schedule(self, ui: Ui) {
        let delay = self.started.get().map_or(Duration::ZERO, |start| {
            Duration::from_secs(2).saturating_sub(start.elapsed())
        });
        let epoch = self.epoch.get();
        ui.pro.owner.run(|| {
            set_timeout(delay, move || {
                if self.epoch.get() != epoch || self.stage.get_untracked() != Stage::Running {
                    return;
                }
                if !self.visible(ui) {
                    self.pause();
                } else if let Err(key) = self.dispatch(ui) {
                    ui.pro.summary.reset();
                    self.error.set(Some(key));
                }
            })
        });
    }

    fn dispatch(self, ui: Ui) -> Result<(), &'static str> {
        let p = ui.pro;
        let route = p.config.route(Tab::Chat).ok_or("pro.error.instance")?;
        let identity = Identity::current(ui, &route)?;
        p.summary.dispatch(ui, route, identity)
    }

    pub(super) fn send<R: Send + 'static>(
        self,
        ui: Ui,
        route: config::Route,
        work: impl FnOnce(pro_service::Service, &AtomicBool) -> Result<R, &'static str> + Send + 'static,
        accept: impl FnOnce(R) -> Result<bool, &'static str> + 'static,
    ) {
        let epoch = self.epoch.get();
        let p = ui.pro;
        let service = p.config.service(route);
        let cancel = Arc::<AtomicBool>::default();
        self.request.replace(Some(Request(cancel.clone())));
        self.busy.set(true);
        self.started.replace(Some(Instant::now()));
        p.owner.run(|| {
            spawn(async move {
                let reply = blocking(move || work(service()?, &cancel))
                    .await
                    .unwrap_or(Err("pro.error.service"));
                self.busy.set(false);
                if self.epoch.get() != epoch || self.stage.get_untracked() != Stage::Running {
                    return;
                }
                self.request.replace(None);

                match reply.and_then(accept) {
                    Ok(done) => {
                        self.progress.update(|n| *n += 1);
                        if done {
                            self.stage.set(Stage::Complete);
                        } else {
                            self.schedule(ui);
                        }
                    }
                    Err(key) => {
                        self.error.set(Some(key));
                        self.pause();
                    }
                }
            })
        });
    }
}

impl Ui {
    pub(in crate::shell) fn watch_ai_batches(self) {
        effect(move || {
            if !self.pro.summary.visible(self) {
                self.pro.summary.pause();
            }
        });
    }
}

// A page-local read or OCR failure is reported and skipped. Permission
// denial, renderer loss and unexpected data stop the entire local review.
pub(super) fn page_items(data: &Value, page: usize) -> Result<Option<Vec<Passage>>, &'static str> {
    if data["page"].as_u64() != Some(page as u64) {
        return Err("pro.error.failed");
    }
    match data["error"].as_str() {
        Some("pdf.no_copy") => Err("pro.error.permission"),
        Some("") => {
            let items =
                Vec::<Passage>::deserialize(&data["passages"]).map_err(|_| "pro.error.failed")?;
            if items.iter().any(|item| {
                item.page != page || item.text.trim().is_empty() || item.rects.is_empty()
            }) {
                return Err("pro.error.failed");
            }
            Ok(Some(items))
        }
        Some(
            "pdf.read_text"
            | "pdf.read_page"
            | "pdf.extract_text"
            | "pdf.page_size"
            | "pdf.render"
            | "pdf.render_area"
            | "pdf.selection_limit"
            | "pro.ocr.failed"
            | "pro.ocr.invalid"
            | "pro.ocr.missing",
        ) => Ok(None),
        _ => Err("pro.error.failed"),
    }
}
