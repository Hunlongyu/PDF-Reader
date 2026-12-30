//! Download consent is separate from recognition. The panel and Settings
//! share one transfer, owned by the window rather than either mounted view.
use super::view::{page_link, primary, small_action};
use super::*;
use crate::ocr::{Tier, models};
use std::sync::atomic::AtomicU8;

const KEY: &str = "reader.pro.ocr_model";
const CACHE: &str = "reader.pro.ocr_cache";

pub(in crate::shell) fn cache_enabled() -> bool {
    !crate::perf::isolated() && Storage::get_item(CACHE).as_deref() == Some("true")
}

fn model_name(tier: Tier) -> &'static str {
    match tier {
        Tier::Tiny => "PP-OCRv6 Tiny",
        Tier::Small => "PP-OCRv6 Small",
        Tier::Medium => "PP-OCRv6 Medium",
    }
}

fn available(tier: Tier) -> bool {
    ocr_dir().is_some_and(|root| models::installed(&root.join(tier.key()), tier))
}

impl Workspace {
    pub(super) fn observed_tier(self) -> Option<Tier> {
        self.models.installed.get().then(|| self.models.tier.get())
    }

    pub(super) fn installed_tier(self) -> Option<Tier> {
        self.models
            .installed
            .get_untracked()
            .then(|| self.ocr_tier())
    }

    pub(in crate::shell) fn ocr_tier(self) -> Tier {
        self.models.tier.get_untracked()
    }
}

#[derive(Default)]
struct Transfer {
    stop: AtomicBool,
    percent: AtomicU8,
}

#[derive(Clone, Copy)]
pub(super) struct Models {
    tier: Signal<Tier>,
    installed: Signal<bool>,
    transfer: Stored<Option<Arc<Transfer>>>,
    progress: Signal<Option<u8>>,
    error: Signal<Option<&'static str>>,
}

impl Models {
    pub(super) fn new() -> Self {
        let tier = Tier::from_key(Storage::get_item(KEY).as_deref());
        let this = Self {
            tier: signal(tier),
            installed: signal(available(tier)),
            transfer: stored(None),
            progress: signal(None),
            error: signal(None),
        };
        cleanup(move || {
            this.transfer.try_with(|job| {
                if let Some(job) = job {
                    job.stop.store(true, Ordering::Relaxed);
                }
            });
        });
        this
    }

    pub(super) fn unavailable(self, ui: Ui, error: Option<&'static str>) {
        self.installed.set(false);
        ui.disable_saved_ocr();
        ui.pro.search_scans.set(false);
        self.error
            .set(error.filter(|key| *key != "pro.ocr.missing"));
    }

    fn track(self, job: Arc<Transfer>) {
        set_timeout(Duration::from_millis(150), move || {
            if self
                .transfer
                .with(|current| current.as_ref().is_some_and(|item| Arc::ptr_eq(item, &job)))
            {
                self.progress.set(Some(job.percent.load(Ordering::Relaxed)));
                self.track(job);
            }
        });
    }

    fn select(self, ui: Ui, tier: Tier) {
        if self.progress.get_untracked().is_some() || self.tier.get_untracked() == tier {
            return;
        }
        if Storage::set_item(KEY, tier.key()).is_err() {
            show_error(t!("pro.ocr.title"), t!("pro.config.storage"));
            return;
        }
        let p = ui.pro;
        p.recognition.cancel();
        p.book.reset();
        p.summary.reset();
        if p.chat.progress.get_untracked().is_some() {
            p.chat.cancel();
        }
        for job in [p.chat, p.translate] {
            if job.reading.get_untracked().is_some() {
                job.cancel();
            }
        }
        self.tier.set(tier);
        ui.viewport.command("ocrTier", json!(tier));
        self.installed.set(available(tier));
        self.error.set(None);
        ui.disable_saved_ocr();
        if p.search_scans.get_untracked() {
            p.search_scans.set(false);
            ui.submit_search();
        }
    }

    fn install(self, p: Workspace) {
        if self.progress.get_untracked().is_some() {
            return;
        }
        let tier = self.tier.get_untracked();
        let Some(dir) = ocr_dir().map(|root| root.join(tier.key())) else {
            self.error.set(Some("pro.ocr.download_failed"));
            return;
        };
        let job = Arc::new(Transfer::default());
        self.transfer.replace(Some(job.clone()));
        self.progress.set(Some(0));
        self.error.set(None);
        let proxy = p.proxy.current.get_untracked();
        p.owner.run(|| {
            self.track(job.clone());
            spawn(async move {
                let result = blocking(move || {
                    models::download(&dir, tier, &proxy, &job.stop, |n| {
                        job.percent.store(n, Ordering::Relaxed)
                    })
                })
                .await
                .unwrap_or(Err("pro.ocr.download_failed"));
                self.transfer.replace(None);
                self.progress.set(None);
                match result {
                    Ok(()) => self.installed.set(true),
                    Err("pro.ocr.cancelled") => {}
                    Err(key) => self.error.set(Some(key)),
                }
            });
        });
    }
}

fn model_control(ui: Ui) -> View {
    let state = ui.pro.models;
    // Keep the stop button mounted as the fill and percentage change.
    let downloading = computed(move || state.progress.get().is_some());
    view().gap(px(5.)).child(dynamic(move || {
        if state.installed.get() {
            return row().child(icon(Icon::Check, 16., ACCENT)).child(
                text(|| t!("pro.ocr.ready"))
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE),
            );
        }
        if downloading.get() {
            let percent = move || state.progress.get().unwrap_or(0);
            return row()
                .gap(px(10.))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(6.))
                        .rounded_full()
                        .bg(LINE)
                        .accessible(true)
                        .role(AccessibilityRole::Progressbar)
                        .label(|| t!("pro.ocr.download"))
                        .accessibility_value(move || {
                            Some(nsh_core::AccessibilityValue {
                                min: Some(0.),
                                max: Some(100.),
                                now: Some(f32::from(percent())),
                                ..Default::default()
                            })
                        })
                        .child(
                            view()
                                .w(move || relative(f32::from(percent()) / 100.))
                                .h_full()
                                .rounded_full()
                                .bg(ACCENT),
                        ),
                )
                .child(
                    text(move || format!("{}%", percent()))
                        .w(px(36.))
                        .text_right()
                        .text_color(ACCENT)
                        .text_size(px(CONTROL)),
                )
                .child(
                    small_action("pro.stop", move || {
                        if let Some(job) = state.transfer.get() {
                            job.stop.store(true, Ordering::Relaxed);
                        }
                    })
                    .bg(TINT),
                );
        }
        let mut result = view().gap(px(6.));
        if let Some(key) = state.error.get() {
            result = result.child(
                text(move || t!(key))
                    .text_color(SUBTLE)
                    .text_size(px(CONTROL)),
            );
        }
        result.child(row().child(primary(
            if state.error.get().is_some() {
                "pro.retry"
            } else {
                "pro.ocr.download"
            },
            move || state.install(ui.pro),
        )))
    }))
}

fn cache_settings(ui: Ui) -> View {
    let enabled = signal(cache_enabled());
    let busy = signal(false);
    let confirm = signal(false);
    let status = signal(None);
    let current = move || {
        if ui.home.get() {
            return None;
        }
        ui.state
            .with(|s| s.fingerprint.filter(|_| !s.identifying && s.count > 0))
    };
    let clear = move |id| {
        if busy.get_untracked() {
            return;
        }
        confirm.set(false);
        busy.set(true);
        status.set(Some("pro.ocr.cache_clearing"));
        spawn(async move {
            let cleared = blocking(move || {
                ocr_dir().is_some_and(|root| crate::ocr::cache::clear(&root, id).is_ok())
            })
            .await
            .unwrap_or(false);
            busy.set(false);
            status.set(Some(if cleared {
                "pro.ocr.cache_cleared"
            } else {
                "pro.ocr.cache_failed"
            }));
        });
    };
    view()
        .gap(px(6.))
        .child(settings::switch_with(
            "pro.ocr.cache",
            "pro.ocr.cache_hint",
            enabled,
            move |next| {
                if !storage_mode::can_save() || Storage::set_item(CACHE, next.to_string()).is_err()
                {
                    show_error(t!("pro.ocr.title"), t!("pro.config.storage"));
                    return;
                }
                enabled.set(next);
                confirm.set(false);
                ui.viewport.command("ocrCache", json!(next));
            },
        ))
        .child(dynamic(move || {
            let buttons = row().gap(px(6.)).justify_end();
            if confirm.get() {
                return buttons
                    .child(small_action("pro.prompt.cancel", move || {
                        confirm.set(false)
                    }))
                    .child(primary("pro.ocr.cache_confirm", move || clear(None)));
            }
            buttons
                .child(
                    small_action("pro.ocr.cache_document", move || {
                        if let Some(id) = current() {
                            clear(Some(id));
                        }
                    })
                    .disabled(move || busy.get() || current().is_none())
                    .disabled_style(|s| s.opacity(0.45)),
                )
                .child(small_action("pro.ocr.cache_all", move || confirm.set(true)).disabled(busy))
        }))
        .child(when(
            move || status.get().is_some(),
            move || {
                text(move || status.get().map(|key| t!(key)).unwrap_or_default())
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE)
            },
        ))
}

pub(in crate::shell) fn ocr_settings(ui: Ui) -> View {
    let models = ui.pro.models;
    let options = Tier::ALL.map(move |tier| {
        let selected = move || models.tier.get() == tier;
        let label = model_name(tier);
        let size = models::size_mb(tier);
        let detail = match tier {
            Tier::Tiny => "pro.ocr.tiny",
            Tier::Small => "pro.ocr.small",
            Tier::Medium => "pro.ocr.medium",
        };
        row()
            .min_h(px(68.))
            .py(px(10.))
            .px(px(12.))
            .gap(px(12.))
            .rounded(px(7.))
            .border_1()
            .border_color(move || if selected() { ACCENT } else { LINE })
            .bg(move || if selected() { TINT } else { BAR })
            .role(AccessibilityRole::Radio)
            .label(label)
            .accessibility_state(move || AccessibilityState {
                checked: Some(if selected() {
                    nsh_core::Checked::True
                } else {
                    nsh_core::Checked::False
                }),
                ..Default::default()
            })
            .cursor_pointer()
            .hover(|s| s.bg(move || if selected() { TINT } else { HOVER }))
            .disabled(move || models.progress.get().is_some())
            .on_press(move || models.select(ui, tier))
            .child(
                view()
                    .size(px(16.))
                    .rounded_full()
                    .border_1()
                    .border_color(move || if selected() { ACCENT } else { SUBTLE })
                    .justify_center()
                    .items_center()
                    .child(when(selected, || {
                        view().size(px(8.)).rounded_full().bg(ACCENT)
                    })),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(5.))
                    .child(
                        text(label)
                            .text_size(px(HEADING))
                            .text_color(INK)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        text(move || t!(detail))
                            .text_size(px(CONTROL))
                            .text_color(SUBTLE),
                    ),
            )
            .child(
                view()
                    .gap(px(4.))
                    .items_end()
                    .child(text(size).text_color(SUBTLE).text_size(px(CONTROL)))
                    .child(when(
                        move || {
                            if selected() {
                                models.installed.get()
                            } else {
                                available(tier)
                            }
                        },
                        || {
                            text(|| t!("pro.ocr.ready"))
                                .text_color(ACCENT)
                                .text_size(px(CONTROL))
                        },
                    )),
            )
    });
    view()
        .gap(px(12.))
        .child(
            text(|| t!("pro.ocr.model"))
                .text_size(px(HEADING))
                .text_color(INK),
        )
        .child(
            view()
                .gap(px(8.))
                .role(AccessibilityRole::Radiogroup)
                .label(|| t!("pro.ocr.model"))
                .children(options),
        )
        .child(when(
            move || !models.installed.get(),
            move || model_control(ui),
        ))
        .child(
            text(|| t!("pro.ocr.detail"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(view().h(px(1.)).bg(LINE))
        .child(
            text(|| t!("pro.ocr.usage"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(view().h(px(1.)).bg(LINE))
        .child(cache_settings(ui))
}

impl Ui {
    fn start_ocr_region(self) {
        let p = self.pro;
        self.cancel_tool(Tab::Ocr);
        let id = p.next_id();
        p.region.set(Some(id));
        self.viewport
            .command("ocrRegion", json!([id, p.ocr_tier()]));
    }

    pub(in crate::shell) fn cancel_ocr_region(self) -> bool {
        if self.pro.region.get_untracked().is_none() {
            return false;
        }
        self.pro.region.set(None);
        self.send("cancelOcrRegion");
        true
    }

    pub(in crate::shell) fn receive_ocr_region(self, data: &Value) {
        let p = self.pro;
        let Some(id) = data[0]
            .as_u64()
            .filter(|&id| p.region.get_untracked() == Some(id))
        else {
            return;
        };
        p.region.set(None);
        // Keep the previous editable result if the gesture was cancelled.
        if data[1] == true {
            p.recognized.set(String::new());
            p.recognized_source.set(None);
            p.recognition.reading.set(Some(Reading {
                id,
                selection: false,
                auto_fill: false,
                auto_translate: false,
            }));
        }
    }

    fn disable_saved_ocr(self) {
        self.panel.disable_saved_ocr();
        self.send("disableSavedOcr");
    }

    pub(in crate::shell) fn toggle_scan_search(self) {
        let p = self.pro;
        if !p.search_scans.get() && !p.models.installed.get() {
            self.show_tool(Tab::Ocr);
            return;
        }
        p.search_scans.set(!p.search_scans.get());
        self.submit_search();
        self.find_ref.focus();
    }

    pub(in crate::shell) fn scan_error(self, key: &str) {
        let error = match key {
            "pro.ocr.invalid" => "pro.ocr.invalid",
            "pro.ocr.missing" => "pro.ocr.missing",
            "pdf.no_copy" => "pro.error.permission",
            _ => "pro.ocr.failed",
        };
        if matches!(error, "pro.ocr.invalid" | "pro.ocr.missing") {
            self.pro.models.unavailable(self, Some(error));
        }
        show_error(t!("pro.ocr.title"), t!(error));
    }
}

pub(in crate::shell) fn ocr_panel(ui: Ui) -> View {
    let p = ui.pro;
    let job = p.recognition;
    let has_text = move || p.recognized.with(|s| !s.trim().is_empty());
    view()
        .flex_1()
        .min_h(px(0.))
        .px(px(12.))
        .py(px(10.))
        .gap(px(10.))
        .child(
            row()
                .gap(px(6.))
                .flex_none()
                .child(
                    text(move || model_name(p.models.tier.get()))
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(HEADING))
                        .text_color(INK),
                )
                .child(dynamic(move || match p.recognized_source.get() {
                    Some((page, _)) => page_link(ui, page),
                    None => row().child(
                        text(move || t!("find.page", page = ui.state.with(|s| s.page)))
                            .text_size(px(CONTROL))
                            .text_color(SUBTLE),
                    ),
                }))
                .child(
                    action(
                        || t!("pro.ocr.settings"),
                        move || ui.show_services(Tab::Ocr),
                    )
                    .size(px(28.))
                    .child(icon(Icon::Settings, 16., SUBTLE)),
                ),
        )
        .child(
            when(
                move || !p.models.installed.get(),
                move || {
                    view()
                        .gap(px(10.))
                        .child(
                            text(move || {
                                t!(
                                    "pro.ocr.install",
                                    size = models::size_mb(p.models.tier.get())
                                )
                            })
                            .text_color(SUBTLE)
                            .text_size(px(BODY)),
                        )
                        .child(model_control(ui))
                },
            )
            .otherwise(move || {
                view()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(9.))
                    .child(dynamic(move || {
                        let actions = row().gap(px(6.)).flex_none().justify_end();
                        if p.region.get().is_some() {
                            return actions
                                .child(
                                    text(|| t!("pro.ocr.region_hint"))
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(CONTROL))
                                        .text_color(SUBTLE),
                                )
                                .child(
                                    small_action("pro.ocr.region_cancel", move || {
                                        ui.cancel_ocr_region();
                                    })
                                    .bg(TINT),
                                );
                        }
                        if job.reading.get().is_some() {
                            return actions
                                .child(small_action("pro.stop", move || job.cancel()).bg(TINT));
                        }
                        actions
                            .child(
                                small_action("pro.ocr.region", move || ui.start_ocr_region())
                                    .h(px(32.))
                                    .bg(TINT),
                            )
                            .child(
                                primary("pro.ocr.run", move || ui.extract(Tab::Ocr, false))
                                    .px(px(9.)),
                            )
                    }))
                    .child(when(
                        move || job.reading.get().is_some() || job.error.get().is_some(),
                        move || {
                            text(move || t!(job.error.get().unwrap_or("pro.ocr.running")))
                                .text_size(px(CONTROL))
                                .text_color(SUBTLE)
                        },
                    ))
                    .child(when(
                        move || {
                            p.recognized_source
                                .get()
                                .is_some_and(|(_, tier)| tier != p.models.tier.get())
                        },
                        move || {
                            text(move || {
                                p.recognized_source
                                    .get()
                                    .map(|(_, tier)| {
                                        t!("pro.ocr.previous", model = model_name(tier))
                                    })
                                    .unwrap_or_default()
                            })
                            .text_size(px(CONTROL))
                            .text_color(SUBTLE)
                        },
                    ))
                    .child(
                        p.editor(p.recognized, element_ref(), |o| &mut o.ocr)
                            .flex_1()
                            .min_h(px(0.))
                            .multiline(true)
                            .px(px(10.))
                            .py(px(9.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(LINE)
                            .bg(BAR)
                            .text_color(INK)
                            .text_size(px(HEADING))
                            .label(|| t!("pro.ocr.output"))
                            .placeholder(|| t!("pro.ocr.hint"))
                            .readonly(move || p.recognized_source.get().is_none())
                            .on_change(move |s: &str| p.recognized.set(s.to_owned())),
                    )
                    .child(
                        row()
                            .flex_none()
                            .gap(px(5.))
                            .justify_end()
                            .child(
                                small_action("pro.copy", move || {
                                    drop(set_clipboard_text(p.recognized.get()))
                                })
                                .disabled(move || !has_text()),
                            )
                            .child(
                                small_action("pro.ocr.transfer", move || {
                                    ui.show_tool(Tab::Translate);
                                    ui.set_translation_source(
                                        &p.recognized.get(),
                                        p.recognized_source.get().map(|(page, _)| page),
                                        p.config.auto_translate.get(),
                                    );
                                })
                                .bg(TINT)
                                .disabled(move || !has_text()),
                            ),
                    )
                    .child(
                        text(move || {
                            if p.config.auto_translate.get() {
                                t!("pro.ocr.auto")
                            } else {
                                t!("pro.ocr.local")
                            }
                        })
                        .text_size(px(11.))
                        .text_color(SUBTLE),
                    )
            }),
        )
}
