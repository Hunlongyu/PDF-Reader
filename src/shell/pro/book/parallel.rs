//! A visible-page reader with explicit, temporary consent to translate.
//! Only the foreground page and (optionally) its immediate successor are
//! extracted. The two share the document's translation memory and rate limit.
use super::*;
use page::{Batch, Page};

mod controls;
mod lexicon;
mod page;
mod paper;
mod selection;
mod split;
mod sync;
use sync::Position;
#[cfg(test)]
mod tests;

pub(in crate::shell::pro) use controls::panel;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Layout {
    #[default]
    Side,
    Stacked,
    Text,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Run {
    #[default]
    Off,
    Once,
    Follow,
}

#[derive(Clone, PartialEq)]
struct Focus {
    id: Identity,
    page: usize,
    count: usize,
}

#[derive(Clone, Copy)]
struct Read {
    id: u64,
    page: usize,
    ahead: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Parallel {
    pub(super) layout: Signal<Layout>,
    split: Signal<bool>,
    frames: Signal<Rc<split::Frames>>,
    recent: Signal<Vec<Rc<Page>>>,
    wide: Signal<bool>,
    mark: Signal<selection::Mark>,
    reverse: Signal<bool>,
    selected: Stored<Option<usize>>,
    run: Signal<Run>,
    ahead: Signal<bool>,
    current: Signal<Option<Rc<Page>>>,
    next: Signal<Option<Rc<Page>>>,
    position: Signal<Position>,
    error: Signal<Option<&'static str>>,
    failed_page: Signal<Option<usize>>,
    changes: Signal<u64>,
    loading: Signal<bool>,
    focus: Stored<Option<Focus>>,
    viewport: Stored<Option<ElementRef>>,
    read: Stored<Option<Read>>,
    flight: Stored<Option<Arc<AtomicBool>>>,
    generation: Stored<u64>,
    single: Stored<bool>,
    settled: Stored<Instant>,
}

impl Parallel {
    pub(super) fn answers_changed(self) {
        self.changes.update(|v| *v = v.wrapping_add(1));
    }

    pub(super) fn new() -> Self {
        Self {
            layout: signal(Layout::default()),
            split: signal(false),
            frames: signal(Rc::default()),
            recent: signal(Vec::new()),
            wide: signal(false),
            mark: signal(selection::Mark::default()),
            reverse: signal(false),
            selected: stored(None),
            run: signal(Run::Off),
            ahead: signal(false),
            current: signal(None),
            next: signal(None),
            position: signal(Position::default()),
            error: signal(None),
            failed_page: signal(None),
            changes: signal(0),
            loading: signal(false),
            focus: stored(None),
            viewport: stored(None),
            read: stored(None),
            flight: stored(None),
            generation: stored(0),
            single: stored(false),
            settled: stored(Instant::now()),
        }
    }

    fn cancel_read(self) {
        if let Some(read) = self.read.replace(None)
            && let Some(viewport) = self.viewport.get()
        {
            viewport.command("cancelTranslationPage", json!(read.id));
        }
    }

    pub(super) fn stop(self) {
        self.run.set(Run::Off);
        if self.read.get().is_some_and(|r| r.ahead) {
            self.cancel_read();
        }
        if let Some(cancel) = self.flight.replace(None) {
            cancel.store(true, Ordering::Release);
        }
        self.next.set(None);
    }

    pub(super) fn hide(self) {
        self.wide.set(false);
        self.recent.set(Vec::new());
        self.reset_selection();
        self.stop();
        self.cancel_read();
        if let Some(viewport) = self.viewport.replace(None) {
            viewport.command("parallelWatch", Value::Null);
        }
        self.focus.replace(None);
        self.generation.with(|v| *v = v.wrapping_add(1));
        self.current.set(None);
        self.position.set(Position::default());
        self.error.set(None);
        self.failed_page.set(None);
        self.ahead.set(false);
        self.single.replace(false);
        self.loading.set(false);
    }

    fn enter(self, ui: Ui, focus: Focus) {
        let same = self
            .focus
            .with(|v| v.as_ref().is_some_and(|f| f.id == focus.id));
        if !same {
            self.hide();
            self.viewport.replace(Some(ui.viewport));
            self.load_memory(ui, focus.id.doc);
        } else {
            self.cancel_read();
            ui.viewport.command("parallelWatch", Value::Null);
            if let Some(page) = self.current.get_untracked() {
                self.recent.update(|pages| {
                    pages.retain(|p| p.number != page.number);
                    pages.insert(0, page);
                    pages.truncate(6);
                });
            }
            // A submitted translation can finish for this same document.
            // Only explicit follow mode may enqueue work for the new page.
            if self.run.get_untracked() == Run::Once {
                self.run.set(Run::Off);
            }
        }
        let number = focus.page;
        self.reset_selection();
        self.focus.replace(Some(focus));
        self.settled
            .replace(Instant::now() + Duration::from_millis(450));
        self.position.set(Position::default());
        self.error.set(None);
        self.failed_page.set(None);
        let ready = self.next.get_untracked().filter(|p| p.number == number);
        self.next.set(None);
        if let Some(page) = ready {
            self.show(ui, page);
        } else {
            self.current.set(None);
            self.pull(ui, number, false);
        }
    }

    fn load_memory(self, ui: Ui, doc: Revision) {
        let b = ui.pro.book;
        if !b.save.get_untracked() || b.plan.with(|p| p.is_some()) {
            return;
        }
        let generation = self.generation.get();
        self.loading.set(true);
        let path = storage_mode::translation_dir();
        ui.pro.owner.run(|| {
            spawn(async move {
                let disk = blocking(move || cache::load(&path?, doc).ok())
                    .await
                    .ok()
                    .flatten();
                if self.generation.get() != generation {
                    return;
                }
                if let Some(answers) = disk {
                    b.memory.with(|m| m.merge(answers));
                    self.answers_changed();
                } else {
                    b.warning.set(true);
                }
                self.loading.set(false);
            })
        });
    }

    fn pull(self, ui: Ui, page: usize, ahead: bool) {
        let Some(focus) = self.focus.get() else {
            return;
        };
        let id = ui.pro.next_id();
        self.read.replace(Some(Read { id, page, ahead }));
        ui.viewport
            .command("translationPage", json!([id, page, focus.id.tier, true]));
    }

    pub(super) fn receive(self, ui: Ui, data: &Value) -> bool {
        let Some(read) = self
            .read
            .get()
            .filter(|r| Some(r.id) == data["id"].as_u64())
        else {
            return false;
        };
        self.read.replace(None);
        let Some(focus) = self.focus.get() else {
            return true;
        };
        match Page::read(read.id, read.page, data, &focus.id) {
            Ok(page) if read.ahead => self.next.set(Some(page)),
            Ok(page) => self.show(ui, page),
            Err(error) => self.fail(read.page, error),
        }
        true
    }

    fn show(self, ui: Ui, page: Rc<Page>) {
        let rects: Vec<_> = page.rows.iter().map(|r| &r.source.rects).collect();
        let watch = json!([page.id, page.number, rects]);
        self.current.set(Some(page));
        ui.viewport.command("parallelWatch", watch);
    }

    fn fail(self, number: usize, key: &'static str) {
        self.stop();
        self.failed_page.set(Some(number));
        self.error.set(Some(key));
        if key == "pro.parallel.alignment" {
            // Only a manual retry can send again. Avoid another ambiguous
            // structured response for providers that don't support batches.
            self.single.replace(true);
        }
    }

    fn start(self, run: Run) {
        self.failed_page.set(None);
        self.error.set(None);
        self.run.set(run);
    }

    fn work(self, b: Book, focus: &Focus, run: Run) -> Work {
        if run == Run::Off {
            return Work::Idle;
        }
        let Some(page) = self.current.get() else {
            return Work::Idle;
        };
        if page.number != focus.page {
            return Work::Idle;
        }
        self.changes.get();
        let batch = |p: &Page| b.memory.with(|m| p.batch(m, self.single.get()));
        let pending = batch(&page);
        if !pending.keys.is_empty() {
            return Work::Send(page.number, pending);
        }
        if run == Run::Once {
            return Work::Done;
        }
        let Some(ahead) = ahead_page(focus, run, self.ahead.get()) else {
            return Work::Idle;
        };
        let Some(next) = self.next.get().filter(|p| p.number == ahead) else {
            return Work::Read(ahead);
        };
        let pending = batch(&next);
        if pending.keys.is_empty() {
            Work::Idle
        } else {
            Work::Send(ahead, pending)
        }
    }

    fn send(self, ui: Ui, focus: Focus, number: usize, batch: Batch) -> Result<(), &'static str> {
        let p = ui.pro;
        let b = p.book;
        if !b.memory.with(|m| m.room_for_batch()) {
            return Err("pro.parallel.capacity");
        }
        let route = p.config.route(Tab::Translate).ok_or("pro.error.instance")?;
        let id = Book::identity(ui, &route)?;
        if id != focus.id {
            return Err("pro.book.changed");
        }
        let mode = if route.deepl() {
            pro_service::ParagraphMode::DeepL
        } else if self.single.get() {
            pro_service::ParagraphMode::Plain
        } else {
            pro_service::ParagraphMode::Numbered
        };
        let service = p.config.service(route);
        let cancel = Arc::new(AtomicBool::new(false));
        self.flight.replace(Some(cancel.clone()));
        let writer = b.writer.get();
        let save = b.save.get_untracked();
        let path = storage_mode::translation_dir();
        b.started.replace(Some(Instant::now()));
        b.workers.update(|v| *v += 1);
        p.owner.run(|| {
            spawn(async move {
                let token = cancel.clone();
                let result = blocking(move || {
                    let service = service()?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("pro.error.cancelled");
                    }
                    let texts = pro_service::translate_paragraphs(
                        service,
                        batch.texts,
                        id.from,
                        id.to,
                        mode,
                        &cancel,
                    )?;
                    if texts.len() != batch.keys.len() {
                        return Err("pro.parallel.alignment");
                    }
                    let mut saved = true;
                    for (key, text) in batch.keys.iter().zip(&texts) {
                        if cancel.load(Ordering::Acquire) {
                            return Err("pro.error.cancelled");
                        }
                        if save && writer.load(Ordering::Acquire) && saved {
                            saved = path.as_ref().is_some_and(|root| {
                                cache::save(root, id.doc, *key, &text.text).is_ok()
                            });
                        }
                    }
                    Ok((batch.keys, texts, saved))
                })
                .await
                .unwrap_or(Err("pro.error.service"));
                if self.flight.with(|v| {
                    v.as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &token))
                }) {
                    self.flight.replace(None);
                    let result = result.and_then(|(keys, texts, saved)| {
                        if !saved {
                            b.warning.set(true);
                        }
                        b.memory.with(|m| {
                            for (key, answer) in keys.into_iter().zip(texts) {
                                m.insert(key, answer.text)?;
                                m.remember_pairs(key, answer.pairs);
                            }
                            Ok(())
                        })
                    });
                    if let Err(key) = result {
                        self.fail(number, key);
                    }
                    self.answers_changed();
                }
                b.workers.update(|v| *v -= 1);
            })
        });
        Ok(())
    }
}

fn ahead_page(focus: &Focus, run: Run, ahead: bool) -> Option<usize> {
    (run == Run::Follow && ahead && focus.page + 1 < focus.count).then_some(focus.page + 1)
}

enum Work {
    Idle,
    Done,
    Read(usize),
    Send(usize, Batch),
}

impl Ui {
    pub(in crate::shell) fn keep_split_reading(self) {
        let s = self.pro.book.parallel;
        if s.split.get_untracked() {
            s.wide.set(true);
        }
    }

    fn parallel_focus(self) -> Result<Option<Focus>, &'static str> {
        let p = self.pro;
        if p.book.mode.get() != Mode::Parallel
            || self.panel.active() != Some(Tab::Translate)
            || !panel::tool_ready(self)
            || self.settings.get()
            || self.home.get()
            || p.automatic.editing.get()
        {
            return Ok(None);
        }
        let Some((page, count, doc)) = self.state.with(|s| {
            ((s.panel_width > 0 || p.book.parallel.wide.get())
                && !s.results_open
                && (1..=s.count).contains(&s.page))
            .then_some((s.page, s.count, s.fingerprint))
        }) else {
            return Ok(None);
        };
        let route = p.config.route(Tab::Translate).ok_or("pro.error.instance")?;
        let from = p.from.get();
        let to = p.to.get();
        if from == to {
            return Err("pro.error.same");
        }
        let id = Identity {
            doc: doc.ok_or("pro.identity.failed")?,
            route: route.service_id(p.config),
            from,
            to,
            tier: p.observed_tier(),
        };
        Ok(Some(Focus {
            id,
            page: page - 1,
            count,
        }))
    }

    pub(in crate::shell::pro) fn watch_parallel(self) {
        let b = self.pro.book;
        let s = b.parallel;
        let visible = computed(move || self.parallel_focus());
        let expanded = computed(move || self.state.with(|st| st.panel_width > 0));
        effect(move || {
            if expanded.get() {
                s.wide.set(false);
            }
        });
        effect(move || {
            let split = matches!(visible.get(), Ok(Some(_))) && s.layout.get() == Layout::Side;
            if split != s.split.get_untracked() {
                s.frames.set(Rc::default());
                s.split.set(split);
                s.reset_selection();
                self.viewport.command("parallelSplit", json!(split));
            }
        });
        effect(move || match visible.get() {
            Ok(Some(focus)) => s.enter(self, focus),
            Ok(None) => s.hide(),
            Err(key) => {
                s.hide();
                s.error.set(Some(key));
            }
        });
        // Timers belong to the effect. Changing page, hiding the panel or
        // revoking consent disposes the queued request before it can start.
        effect(move || {
            let run = s.run.get();
            if run == Run::Off || s.loading.get() || b.workers.get() != 0 || b.clearing.get() {
                return;
            }
            let Ok(Some(focus)) = visible.get() else {
                return;
            };
            match s.work(b, &focus, run) {
                Work::Idle => {}
                Work::Done => s.run.set(Run::Off),
                Work::Read(page) => {
                    if s.read.get().is_none() {
                        s.pull(self, page, true);
                    }
                }
                Work::Send(page, batch) => {
                    let now = Instant::now();
                    let due = b
                        .started
                        .get()
                        .map_or(now, |t| t + INTERVAL)
                        .max(s.settled.get());
                    set_timeout(due.saturating_duration_since(now), move || {
                        if s.run.get_untracked() == run
                            && b.workers.get_untracked() == 0
                            && s.focus.get().as_ref() == Some(&focus)
                            && self.parallel_focus().ok().flatten().as_ref() == Some(&focus)
                            && let Err(key) = s.send(self, focus, page, batch)
                        {
                            s.fail(page, key);
                        }
                    });
                }
            }
        });
    }

    pub(in crate::shell) fn parallel_position(self, data: &Value) {
        let s = self.pro.book.parallel;
        if let Some(index) = data["index"].as_u64().map(|n| n as usize)
            && s.current.with_untracked(|v| {
                v.as_ref().is_some_and(|p| {
                    Some(p.id) == data["id"].as_u64()
                        && Some(p.number as u64) == data["page"].as_u64()
                        && index < p.rows.len()
                })
            })
        {
            let fraction = data["fraction"]
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
                .map(|v| v as f32);
            s.position.set(Position { index, fraction });
        }
    }
}
