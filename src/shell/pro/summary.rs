//! Document-scoped, opt-in summaries. Extraction and review never start a
//! service request. Only a visible, explicitly confirmed queue can send.
use super::*;
use batches::{Identity, Run, Stage};
use plan::Plan;
use pro_service::summary::{self as api, Input, Kind, Point, Step};

mod controls;
mod plan;
#[cfg(test)]
mod tests;

pub(super) use controls::panel;

#[derive(Default, Clone, Copy, PartialEq)]
enum Scope {
    #[default]
    Current,
    Chapter,
    All,
}

#[derive(Default)]
pub(super) struct Draft {
    scope: Scope,
    chapter: usize,
    index: usize,
    stage: Stage,
    plan: Option<Plan>,
    error: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub(super) struct Summary {
    run: Run,
    index: Signal<usize>,
    scope: Signal<Scope>,
    chapter: Signal<usize>,
    plan: Stored<Option<Plan>>,
}

impl std::ops::Deref for Summary {
    type Target = Run;
    fn deref(&self) -> &Run {
        &self.run
    }
}

impl Summary {
    pub(super) fn new() -> Self {
        Self {
            run: Run::new(),
            index: signal(0),
            scope: signal(Scope::Current),
            chapter: signal(0),
            plan: stored(None),
        }
    }

    pub(super) fn reset(self) {
        self.run.reset();
        self.index.set(0);
        self.plan.replace(None);
    }

    pub(super) fn pause(self) {
        if self.stage.get_untracked() == Stage::Reading {
            self.reset();
        } else {
            self.run.pause();
        }
    }

    pub(super) fn snapshot(self) -> Draft {
        self.pause();
        Draft {
            scope: self.scope.get_untracked(),
            chapter: self.chapter.get_untracked(),
            index: self.index.get_untracked(),
            stage: self.stage.get_untracked(),
            plan: self.plan.replace(None),
            error: self.error.get_untracked(),
        }
    }

    pub(super) fn restore(self, draft: Draft) {
        self.interrupt();
        self.progress
            .set(draft.plan.as_ref().map_or(0, |p| p.results.len()));
        self.plan.replace(draft.plan);
        self.scope.set(draft.scope);
        self.chapter.set(draft.chapter);
        self.index.set(draft.index);
        self.stage.set(draft.stage);
        self.error.set(draft.error);
    }

    fn prepare(self, ui: Ui) -> Result<(), &'static str> {
        if self.stage.get_untracked() != Stage::Setup || !self.visible(ui) {
            return Ok(());
        }
        if ui.pro.book.reading() {
            return Err("pro.summary.wait");
        }
        let route = ui.pro.config.route(Tab::Chat).ok_or("pro.error.instance")?;
        let identity = Identity::current(ui, &route)?;
        let (page, count) = ui.state.with_untracked(|s| (s.page, s.count));
        let scope = self.scope.get_untracked();
        let sections = ui.pro.book.chapters.with_untracked(|outline| {
            if scope != Scope::Current && outline.is_none() {
                return Err("pro.summary.wait");
            }
            plan::sections(
                scope,
                page,
                count,
                self.chapter.get_untracked(),
                outline.as_deref().unwrap_or_default(),
            )
        })?;
        self.reset();
        self.plan
            .replace(Some(Plan::new(identity, route.label, sections)));
        self.stage.set(Stage::Reading);
        self.read_next(ui);
        Ok(())
    }

    fn read_next(self, ui: Ui) {
        let next = self.plan.with(|plan| {
            let p = plan.as_ref()?;
            (p.read < p.pages()).then_some((p.first + p.read, p.identity.tier))
        });
        if let Some((page, tier)) = next {
            self.run.read(ui, page, tier);
        } else {
            let result = self
                .plan
                .with(|plan| plan.as_mut().ok_or("pro.error.failed")?.finish());
            if let Err(key) = result {
                self.reset();
                self.error.set(Some(key));
                return;
            }
            self.progress.set(0);
            self.stage.set(Stage::Review);
        }
    }

    pub(super) fn receive(self, ui: Ui, data: &Value) -> bool {
        if !self.run.take(data) {
            return false;
        }
        let result = self
            .plan
            .with(|plan| plan.as_mut().ok_or("pro.error.failed")?.add(data));
        match result {
            Ok(read) => {
                self.progress.set(read);
                self.read_next(ui);
            }
            Err(key) => {
                self.reset();
                self.error.set(Some(key));
            }
        }
        true
    }

    fn confirm(self, ui: Ui) {
        if self
            .plan
            .with(|p| p.as_ref().is_some_and(|p| p.results.len() < p.total()))
        {
            self.run.confirm(ui);
        }
    }

    pub(super) fn dispatch(
        self,
        ui: Ui,
        route: config::Route,
        identity: Identity,
    ) -> Result<(), &'static str> {
        let plan::Batch {
            step,
            inputs,
            origins,
        } = self
            .plan
            .with(|plan| plan.as_ref().filter(|p| p.identity == identity)?.next())
            .ok_or("pro.book.changed")?;
        self.run.send(
            ui,
            route,
            move |service, cancel| api::summarize(service, inputs, step, identity.chinese, cancel),
            move |points| {
                self.plan.with(|plan| {
                    plan.as_mut()
                        .ok_or("pro.book.changed")?
                        .accept(points, &origins)
                })
            },
        );
        Ok(())
    }
}
