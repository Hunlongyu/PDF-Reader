//! Persist only public connection settings in NSH. Keyring operations can
//! outlive this settings page, so their state belongs to the reader.
mod catalog;
mod picker;
mod selector;
use super::*;
use crate::{pro_keys, pro_service, proxy::Proxy};
use catalog::{Catalog, Choice, Connection, Instance, Source};
pub(super) use selector::selector;
use std::collections::HashMap;

const DEEPL: &str = "reader.pro.translation";

const ENGINE: &str = "reader.pro.deepl";
const AUTO_FILL: &str = "reader.pro.auto_fill";
const AUTO_TRANSLATE: &str = "reader.pro.auto_translate";
const SAVING: &str = "pro.config.saving";
const DELETE_FAILED: &str = "pro.error.delete";
const TESTING: &str = "pro.config.testing";
const CONNECTED: &str = "pro.config.connected";
const UNSAVED: &str = "pro.config.connected_unsaved";

pub(super) struct Route {
    source: Source,
    connection: Connection,
    pub(super) label: String,
}

// Only selections belong to an open document. The instance list, credentials
// and persisted defaults belong to the reader and never travel with a tab.
#[derive(Clone, Default)]
pub(super) struct PanelModels {
    chat: Option<Choice>,
    translation: Option<Choice>,
    deepl: bool,
    chat_revision: u64,
    settings_revision: u64,
    used_chat: bool,
    used_translation: bool,
}

impl PanelModels {
    fn for_document(mut self, saved: Option<Self>) -> Self {
        // Global settings changes, including deleting an instance or replacing
        // a key, take precedence over choices from an older session.
        if let Some(saved) = saved.filter(|s| s.settings_revision == self.settings_revision) {
            if saved.used_chat {
                self.chat = saved.chat;
                self.chat_revision = saved.chat_revision;
            }
            if saved.used_translation {
                self.translation = saved.translation;
                self.deepl = saved.deepl;
            }
        }
        self
    }

    fn apply(&self, catalog: &mut Catalog) {
        catalog.chat.clone_from(&self.chat);
        catalog.translation.clone_from(&self.translation);
    }
}

impl Route {
    pub(super) fn service_id(&self, config: Config) -> String {
        let account = self.connection.account(self.source);
        let version = config
            .key_versions
            .with(|v| v.get(&account).cloned())
            .or_else(|| Storage::get_item(&format!("reader.pro.credential_version.{account}")))
            .unwrap_or_default();
        format!("{account}:{version}:{}", self.connection.model)
    }

    pub(super) fn deepl(&self) -> bool {
        self.source == Source::DeepL
    }

    pub(super) fn conversation(&self, config: Config) -> String {
        format!(
            "{}-{}",
            self.connection.account(self.source),
            config.chat_revision.get()
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct Config {
    proxy: Signal<Proxy>,
    catalog: Signal<Catalog>,
    defaults: Stored<PanelModels>,
    deepl: Signal<bool>,
    pub(super) auto_fill: Signal<bool>,
    pub(super) auto_translate: Signal<bool>,
    translation: Signal<Connection>,
    editing: Signal<u64>,
    ai_status: Signal<&'static str>,
    deepl_status: Signal<&'static str>,
    chat_revision: Stored<u64>,
    // Only pending keyring writes and session-only overrides. An empty
    // override suppresses an old credential if the OS refuses to delete it.
    temporary: Stored<HashMap<String, String>>,
    key_versions: Stored<HashMap<String, String>>,
}

impl Config {
    pub(super) fn new(proxy: Signal<Proxy>) -> Self {
        let catalog = Catalog::load();
        let deepl = Storage::get_item(ENGINE).as_deref() == Some("true");
        let editing = catalog
            .entries
            .first()
            .map(|i| i.id)
            .unwrap_or_else(|| catalog.new_id());
        Self {
            proxy,
            defaults: stored(PanelModels {
                chat: catalog.chat.clone(),
                translation: catalog.translation.clone(),
                deepl,
                ..Default::default()
            }),
            catalog: signal(catalog),
            deepl: signal(deepl),
            auto_fill: signal(Storage::get_item(AUTO_FILL).as_deref() == Some("true")),
            auto_translate: signal(Storage::get_item(AUTO_TRANSLATE).as_deref() == Some("true")),
            translation: signal(
                Storage::get_item(DEEPL)
                    .and_then(|value| serde_json::from_str(&value).ok())
                    .unwrap_or_else(|| Connection {
                        endpoint: "https://api-free.deepl.com/v2/translate".into(),
                        model: String::new(),
                    }),
            ),
            editing: signal(editing),
            ai_status: signal(""),
            deepl_status: signal(""),
            chat_revision: stored(0),
            temporary: stored(HashMap::new()),
            key_versions: stored(HashMap::new()),
        }
    }

    pub(super) fn snapshot(self, tools: &[Tab]) -> PanelModels {
        self.catalog.with_untracked(|catalog| PanelModels {
            chat: catalog.chat.clone(),
            translation: catalog.translation.clone(),
            deepl: self.deepl.get_untracked(),
            chat_revision: self.chat_revision.get(),
            settings_revision: self.defaults.with(|d| d.settings_revision),
            used_chat: tools.contains(&Tab::Chat),
            used_translation: tools.contains(&Tab::Translate),
        })
    }

    pub(super) fn restore(self, saved: Option<PanelModels>) {
        let models = self.defaults.get().for_document(saved);
        self.catalog.update(|c| models.apply(c));
        self.deepl.set(models.deepl);
        self.chat_revision.replace(models.chat_revision);
    }

    fn settings_changed(self) {
        self.defaults.with(|d| {
            d.settings_revision = d.settings_revision.wrapping_add(1);
            d.chat_revision = d.chat_revision.wrapping_add(1);
        });
    }

    fn status(self, source: Source) -> Signal<&'static str> {
        match source {
            Source::Ai(_) => self.ai_status,
            Source::DeepL => self.deepl_status,
        }
    }

    fn current(self, source: Source) -> Option<Connection> {
        match source {
            Source::DeepL => Some(self.translation.get()),
            Source::Ai(id) => self
                .catalog
                .with(|c| c.find(id).map(|i| i.connection.clone())),
        }
    }

    fn edit(self, id: u64) {
        if self.ai_status.get_untracked() != SAVING {
            self.ai_status.set("");
            self.editing.set(id);
        }
    }

    pub(super) fn focus_chat(self) {
        if let Some(id) = self
            .catalog
            .with_untracked(|c| c.chat.as_ref().map(|ch| ch.id))
        {
            self.edit(id);
        }
    }

    pub(super) fn route(self, tab: Tab) -> Option<Route> {
        if tab == Tab::Translate && self.deepl.get() {
            return Some(Route {
                source: Source::DeepL,
                connection: self.translation.get(),
                label: "DeepL".into(),
            });
        }
        self.catalog.with(|c| {
            let (item, model) = c.resolve(tab)?;
            Some(Route {
                source: Source::Ai(item.id),
                connection: Connection {
                    endpoint: item.connection.endpoint.clone(),
                    model: model.into(),
                },
                label: format!("{} · {model}", item.name),
            })
        })
    }

    fn invalidate(self, ui: Ui, tab: Tab) {
        if tab == Tab::Chat {
            ui.pro.summary.reset();
            self.chat_revision.replace(self.defaults.with(|d| {
                d.chat_revision = d.chat_revision.wrapping_add(1);
                d.chat_revision
            }));
        } else {
            ui.pro.cancel_automatic();
            ui.pro.book.reset();
        }
        // A model switch must not reset a pending or failed PDF text extraction.
        let job = ui.pro.job(tab);
        if job.reading.get_untracked().is_none() && job.failed_read.get_untracked().is_none() {
            job.cancel();
        }
    }

    fn invalidate_source(self, ui: Ui, source: Source) {
        self.settings_changed();
        for tab in [Tab::Chat, Tab::Translate] {
            if self.route(tab).is_some_and(|r| r.source == source) {
                self.invalidate(ui, tab);
            }
        }
    }

    fn update(
        self,
        ui: Ui,
        change: impl Fn(&mut Catalog) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        // Apply only the user's explicit edit to the persisted catalog. For
        // example, choosing a translator must not save a restored chat choice.
        let mut next = self.catalog.get_untracked();
        let mut persisted = next.clone();
        self.defaults.with(|d| d.apply(&mut persisted));
        change(&mut next)?;
        change(&mut persisted)?;
        persisted.persist()?;
        self.defaults.with(|d| {
            d.chat = persisted.chat;
            d.translation = persisted.translation;
        });
        if ui.settings.get_untracked()
            || self
                .catalog
                .with_untracked(|prev| prev.entries != next.entries)
        {
            self.settings_changed();
        }
        self.catalog.with_untracked(|prev| {
            for tab in [Tab::Chat, Tab::Translate] {
                if tab == Tab::Translate && self.deepl.get_untracked() {
                    continue;
                }
                if prev.target(tab) != next.target(tab) {
                    self.invalidate(ui, tab);
                }
            }
        });
        self.catalog.set(next);
        Ok(())
    }

    fn engine(self, ui: Ui, deepl: bool) -> Result<(), &'static str> {
        if self.defaults.with(|d| d.deepl) != deepl {
            Storage::set_item(ENGINE, deepl.to_string()).map_err(|_| "pro.config.storage")?;
            self.defaults.with(|d| d.deepl = deepl);
        }
        if self.deepl.get_untracked() != deepl {
            if ui.settings.get_untracked() {
                self.settings_changed();
            }
            self.invalidate(ui, Tab::Translate);
            self.deepl.set(deepl);
        }
        Ok(())
    }

    fn select(self, ui: Ui, tab: Tab, choice: Choice) -> Result<(), &'static str> {
        self.update(ui, |c| c.select(tab, choice.clone()))?;
        if tab == Tab::Translate {
            self.engine(ui, false)?;
        }
        Ok(())
    }

    pub(super) fn service(
        self,
        route: Route,
    ) -> impl FnOnce() -> Result<pro_service::Service, &'static str> + Send + 'static {
        self.service_for(route.source, route.connection, String::new())
    }

    fn service_for(
        self,
        source: Source,
        connection: Connection,
        draft_key: String,
    ) -> impl FnOnce() -> Result<pro_service::Service, &'static str> + Send + 'static {
        // Snapshot the route on the UI thread, including for draft tests
        // and catalog lookups. Background workers cannot access UI signals.
        let proxy = self.proxy.get_untracked();
        let account = connection.account(source);
        let temporary = if draft_key.is_empty() {
            self.temporary.with(|keys| keys.get(&account).cloned())
        } else {
            Some(draft_key)
        };
        move || {
            // Look up the key by the exact draft address, even for a base URL.
            // Listing models does not require a model. Chat validates it in Task::payload.
            let endpoint = if source == Source::DeepL {
                pro_service::validate(&connection.endpoint)?;
                connection.endpoint
            } else {
                pro_service::chat_endpoint(&connection.endpoint)?
            };
            // The transport permits an empty key only on the loopback interface.
            let key = match temporary {
                Some(key) => key,
                None => pro_keys::read(&account)
                    .map_err(|_| "pro.error.keyring")?
                    .unwrap_or_default(),
            };
            Ok(pro_service::Service {
                proxy,
                endpoint,
                model: connection.model,
                key,
            })
        }
    }

    fn delete_instance(self, ui: Ui, id: u64) {
        if self.ai_status.get_untracked() == SAVING {
            return;
        }
        let Some(accounts) = self
            .catalog
            .with_untracked(|c| c.find(id).map(Instance::accounts))
        else {
            return;
        };
        self.ai_status.set(SAVING);
        self.invalidate_source(ui, Source::Ai(id));
        ui.pro.owner.run(|| {
            spawn(async move {
                // Keep the entry available for retry if the OS keyring is locked.
                let result = blocking(move || {
                    accounts
                        .iter()
                        .try_for_each(|account| pro_keys::write(account, ""))
                })
                .await;
                if !matches!(result, Ok(Ok(()))) {
                    self.ai_status.set(DELETE_FAILED);
                    return;
                }
                self.remove_entry(ui, id, "pro.config.deleted");
            });
        });
    }

    fn remove_entry(self, ui: Ui, id: u64, message: &'static str) {
        let Some(accounts) = self
            .catalog
            .with_untracked(|c| c.find(id).map(Instance::accounts))
        else {
            return;
        };
        self.temporary.with(|keys| {
            for account in accounts {
                keys.remove(&account);
            }
        });
        match self.update(ui, |c| {
            c.remove(id);
            Ok(())
        }) {
            Ok(()) => {
                self.editing.set(self.catalog.with_untracked(|c| {
                    c.entries
                        .first()
                        .map(|i| i.id)
                        .unwrap_or_else(|| c.new_id())
                }));
                self.ai_status.set(message);
            }
            Err(error) => self.ai_status.set(error),
        }
    }

    fn write_key(self, ui: Ui, source: Source, connection: &Connection, key: String) {
        use std::hash::{BuildHasher, RandomState};
        let status = self.status(source);
        let account = connection.account(source);
        let remove = key.is_empty();
        self.invalidate_source(ui, source);
        // Changing accounts at the same address must not restore another
        // account's translations. Never persist the key or its digest.
        let version = format!("{:016x}", RandomState::new().hash_one(&account));
        self.key_versions
            .with(|v| v.insert(account.clone(), version.clone()));
        status.set(SAVING);
        self.temporary.with(|keys| {
            keys.insert(account.clone(), key.clone());
        });
        ui.pro.owner.run(|| {
            spawn(async move {
                let target = account.clone();
                let result = blocking(move || pro_keys::write(&target, &key)).await;
                let saved = matches!(result, Ok(Ok(())));
                if saved {
                    let _ = Storage::set_item(
                        format!("reader.pro.credential_version.{account}"),
                        version,
                    );
                    self.temporary.with(|keys| {
                        keys.remove(&account);
                    });
                }
                status.set(match (saved, remove) {
                    (true, false) => "pro.config.saved",
                    (true, true) => "pro.config.removed",
                    (false, false) => "pro.config.temporary",
                    (false, true) => "pro.config.remove_failed",
                });
            });
        });
    }
}

// A worker may finish after an edit, page switch or dialog dismissal.
#[derive(Clone, Copy)]
struct Pending(Stored<Option<Arc<AtomicBool>>>);

impl Pending {
    fn new() -> Self {
        let slot = stored(None::<Arc<AtomicBool>>);
        cleanup(move || {
            slot.try_with(|value| {
                if let Some(flag) = value {
                    flag.store(true, Ordering::Release);
                }
            });
        });
        Self(slot)
    }

    fn cancel(self) {
        if let Some(flag) = self.0.replace(None) {
            flag.store(true, Ordering::Release);
        }
    }

    fn run<T: Send + 'static>(
        self,
        work: impl FnOnce(&AtomicBool) -> Result<T, &'static str> + Send + 'static,
        done: impl FnOnce(Result<T, &'static str>) + 'static,
    ) {
        self.cancel();
        let flag = Arc::new(AtomicBool::new(false));
        self.0.replace(Some(flag.clone()));
        spawn(async move {
            let worker = flag.clone();
            let result = blocking(move || work(&worker))
                .await
                .unwrap_or(Err("pro.error.service"));
            if !flag.load(Ordering::Acquire) {
                self.0.replace(None);
                done(result);
            }
        });
    }
}

#[derive(Clone, Copy)]
struct Form {
    source: Source,
    status: Signal<&'static str>,
    name: Signal<String>,
    // In the reader the picker applies only to one tool, never to the instance.
    tool: Option<(Tab, Signal<bool>)>,
    endpoint: Signal<String>,
    model: Signal<String>,
    key: Signal<String>,
    confirm: Signal<bool>,
    deleting: Signal<bool>,
    // A connection result is only valid for this draft, while the page is open.
    test_status: Signal<&'static str>,
    pending: Pending,
}

impl Form {
    fn new(config: Config, source: Source) -> Self {
        let current = config.current(source).unwrap_or_else(|| {
            if config.catalog.with(|c| c.entries.is_empty()) {
                Connection {
                    endpoint: "https://api.openai.com/v1/chat/completions".into(),
                    model: "gpt-4o-mini".into(),
                }
            } else {
                Connection::default()
            }
        });
        let name = match source {
            Source::Ai(id) => config
                .catalog
                .with(|c| c.find(id).map(|i| i.name.clone()).unwrap_or_default()),
            Source::DeepL => String::new(),
        };
        Self {
            source,
            status: config.status(source),
            name: signal(name),
            tool: None,
            endpoint: signal(current.endpoint),
            model: signal(current.model),
            key: signal(String::new()),
            confirm: signal(false),
            deleting: signal(false),
            test_status: signal(""),
            pending: Pending::new(),
        }
    }

    fn busy(self) -> bool {
        self.status.get() == SAVING
    }

    fn inputs(self) -> Result<(Connection, String), &'static str> {
        let connection = Connection {
            endpoint: self.endpoint.with(|s| s.trim().to_string()),
            model: self.model.with(|s| s.trim().to_string()),
        };
        let key = self.key.with(|s| s.trim().to_string());
        if key.len() > 2560 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("pro.error.auth");
        }
        Ok((connection, key))
    }

    fn draft(self) -> Result<(Connection, String), &'static str> {
        let (connection, key) = self.inputs()?;
        connection.validate(self.source == Source::DeepL)?;
        Ok((connection, key))
    }

    fn reset_test(self) {
        self.pending.cancel();
        self.deleting.set(false);
        self.test_status.set("");
    }

    fn test(self, ui: Ui) {
        if self.busy() || self.test_status.get_untracked() == TESTING {
            return;
        }
        self.confirm.set(false);
        let (connection, key) = match self.draft() {
            Ok(draft) => draft,
            Err(message) => {
                self.test_status.set(message);
                return;
            }
        };
        let changed =
            !key.is_empty() || ui.pro.config.current(self.source).as_ref() != Some(&connection);
        let deepl = self.source == Source::DeepL;
        let service = ui.pro.config.service_for(self.source, connection, key);
        self.test_status.set(TESTING);
        self.pending.run(
            move |cancel| pro_service::test_connection(service()?, deepl, cancel),
            move |result| {
                self.test_status.set(match result {
                    Ok(()) if changed => UNSAVED,
                    Ok(()) => CONNECTED,
                    Err(message) => message,
                })
            },
        );
    }

    fn save(self, ui: Ui) {
        if self.busy() {
            return;
        }
        self.reset_test();
        self.confirm.set(false);
        let status = self.status;
        let (connection, key) = match self.draft() {
            Ok(draft) => draft,
            Err(message) => {
                if self.tool.is_some() {
                    show_error(t!("pro.config.model"), t!(message));
                } else {
                    status.set(message);
                }
                return;
            }
        };
        let config = ui.pro.config;
        if let (Source::Ai(id), Some((tab, editing))) = (self.source, self.tool) {
            let choice = Choice {
                id,
                model: Some(connection.model),
            };
            match config.select(ui, tab, choice) {
                Ok(()) => editing.set(false),
                Err(error) => show_error(t!("pro.config.model"), t!(error)),
            }
            return;
        }
        match self.source {
            Source::Ai(id) => {
                let name = self.name.with(|name| name.trim().to_owned());
                let instance = Instance::new(id, name, connection.clone());
                if let Err(error) = config.update(ui, |c| c.save(instance.clone())) {
                    status.set(error);
                    return;
                }
                self.name.set(
                    config
                        .catalog
                        .with_untracked(|c| c.find(id).unwrap().name.clone()),
                );
            }
            Source::DeepL => {
                let stored = serde_json::to_string(&connection).expect("string fields");
                if Storage::set_item(DEEPL, stored).is_err() {
                    status.set("pro.config.storage");
                    return;
                }
                if config.translation.get_untracked() != connection {
                    config.invalidate_source(ui, Source::DeepL);
                    config.translation.set(connection.clone());
                }
            }
        }
        self.endpoint.set(connection.endpoint.clone());
        self.model.set(connection.model.clone());
        self.key.set(String::new());
        if key.is_empty() {
            status.set("pro.config.saved");
        } else {
            config.write_key(ui, self.source, &connection, key);
        }
    }

    fn edit(self, value: Signal<String>, s: &str) {
        if self.busy() {
            return;
        }
        if value == self.endpoint && value.with(|v| v != s) {
            // A draft key belongs only to the address it was entered for.
            self.key.set(String::new());
        }
        self.confirm.set(false);
        self.reset_test();
        if self.tool.is_none() {
            self.status.set("");
        }
        value.set(s.to_owned());
    }

    fn field(self, ui: Ui, title: &'static str, value: Signal<String>) -> View {
        let secret = value == self.key;
        let row = row().gap(px(8.)).child(
            text(move || t!(title))
                .flex_none()
                .w(px(66.))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        );
        if value == self.model {
            return row.child(picker::view(self, ui));
        }
        let row = row.child(
            crate::shell::field()
                .flex_1()
                .min_w(px(0.))
                .label(move || t!(title))
                .placeholder(move || {
                    if secret {
                        if ui
                            .pro
                            .config
                            .current(self.source)
                            .is_some_and(|c| c.endpoint == self.endpoint.get())
                        {
                            t!("pro.config.keep")
                        } else {
                            t!("pro.config.enter")
                        }
                    } else if value == self.name {
                        t!("pro.config.auto_name")
                    } else if value == self.endpoint {
                        "https://".into()
                    } else {
                        String::new()
                    }
                })
                .masked(secret)
                .auto_correct(false)
                .disabled(move || self.busy())
                .spell_check(false)
                .value(value)
                .on_change(move |s: &str| self.edit(value, s))
                .on_submit(move |_: &str| self.save(ui)),
        );
        if !secret {
            return row;
        }
        row.child(dynamic(move || {
            let confirm = self.confirm.get();
            let label = if confirm {
                "pro.config.confirm"
            } else {
                "pro.config.remove"
            };
            popup::command(label, if confirm { INK } else { SUBTLE }, move || {
                if self.confirm.get_untracked() {
                    self.confirm.set(false);
                    self.reset_test();
                    self.key.set(String::new());
                    if let Some(conn) = ui.pro.config.current(self.source) {
                        ui.pro
                            .config
                            .write_key(ui, self.source, &conn, String::new());
                    }
                } else {
                    self.confirm.set(true);
                }
            })
            .disabled(move || {
                self.busy()
                    || self.endpoint.with(|url| {
                        ui.pro
                            .config
                            .current(self.source)
                            .is_none_or(|c| &c.endpoint != url)
                    })
            })
            .disabled_style(|s| s.opacity(0.4))
            .hover(|s| s.bg(HOVER))
        }))
    }

    fn view(self, ui: Ui) -> View {
        let title = if self.source == Source::DeepL {
            "pro.config.deepl"
        } else {
            "pro.config.chat"
        };
        let status = move || match self.test_status.get() {
            "" => self.status.get(),
            key => key,
        };
        let section = view().gap(px(7.)).child(
            row()
                .gap(px(6.))
                .child(
                    text(move || t!(title))
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(INK),
                )
                .child(
                    popup::command("pro.config.test", ACCENT, move || self.test(ui))
                        .hover(|s| s.bg(HOVER))
                        .active(|s| s.bg(PRESSED))
                        .disabled(move || self.busy() || self.test_status.get() == TESTING)
                        .disabled_style(|s| s.opacity(0.45)),
                )
                .child(
                    popup::command("pro.config.save", ACCENT, move || self.save(ui))
                        .bg(TINT)
                        .hover(|s| s.bg(HOVER))
                        .active(|s| s.bg(PRESSED))
                        .disabled(move || self.busy())
                        .disabled_style(|s| s.opacity(0.45)),
                ),
        );
        let section = if self.source == Source::DeepL {
            section
        } else {
            section.child(self.field(ui, "pro.config.name", self.name))
        };
        let section = section
            .child(self.field(ui, "pro.config.endpoint", self.endpoint))
            .child(self.field(ui, "pro.config.key", self.key));
        let section = if self.source == Source::DeepL {
            section
        } else {
            section.child(self.field(ui, "pro.config.default", self.model))
        };
        section.child(when(
            move || !status().is_empty(),
            move || {
                text(move || t!(status()))
                    .text_size(px(CONTROL))
                    .text_color(move || match self.test_status.get() {
                        CONNECTED | UNSAVED => AdaptiveColor::rgb(0x167445, 0x86d5ad),
                        TESTING => SUBTLE,
                        "" if !status().starts_with("pro.error.") => ACCENT,
                        _ => AdaptiveColor::rgb(0xb13e29, 0xffb3a7),
                    })
            },
        ))
    }
}

fn rule() -> View {
    view().h(px(1.)).bg(popup::RULE)
}

fn note(key: &'static str) -> View {
    view().child(
        text(move || t!(key))
            .text_size(px(CONTROL))
            .text_color(SUBTLE),
    )
}

fn model_row(ui: Ui, tab: Tab) -> View {
    let title = if tab == Tab::Chat {
        "pro.config.chat_model"
    } else {
        "pro.config.translation_model"
    };
    row()
        .gap(px(12.))
        .child(text(move || t!(title)).text_size(px(BODY)).text_color(INK))
        .child(selector(ui, tab, signal(false)))
}

pub(in crate::shell) fn ai_settings(ui: Ui) -> View {
    let config = ui.pro.config;
    view()
        .child(dynamic(move || {
            let id = config.editing.get();
            // Disposing this editor also invalidates outstanding tests and model queries.
            let form = nsh_core::element::untracked(move || Form::new(config, Source::Ai(id)));
            let mut controls = row().gap(px(5.)).child(selector::editor(ui, id)).child(
                popup::command("pro.config.add", ACCENT, move || {
                    config.edit(config.catalog.with_untracked(Catalog::new_id));
                })
                .hover(|s| s.bg(HOVER))
                .disabled(move || form.busy() || config.catalog.with(|c| c.find(id).is_none()))
                .disabled_style(|s| s.opacity(0.4)),
            );
            controls = controls.child(when(
                move || config.catalog.with(|c| c.find(id).is_some()),
                move || {
                    dynamic(move || {
                        let confirm = form.deleting.get();
                        popup::command(
                            if confirm {
                                "pro.config.confirm_delete"
                            } else {
                                "pro.config.delete"
                            },
                            if confirm {
                                AdaptiveColor::rgb(0xb13e29, 0xffb3a7)
                            } else {
                                SUBTLE
                            },
                            move || {
                                if form.deleting.get_untracked() {
                                    form.deleting.set(false);
                                    config.delete_instance(ui, id);
                                } else {
                                    form.reset_test();
                                    form.confirm.set(false);
                                    form.deleting.set(true);
                                }
                            },
                        )
                        .hover(|s| s.bg(HOVER))
                        .disabled(move || form.busy())
                        .disabled_style(|s| s.opacity(0.4))
                    })
                },
            ));
            view()
                .gap(px(10.))
                .child(controls)
                .child(when(form.deleting, || note("pro.config.delete_note")))
                .child(rule())
                .child(form.view(ui))
                .child(when(
                    move || config.ai_status.get() == DELETE_FAILED,
                    move || {
                        row().child(
                            popup::command("pro.config.forget", ACCENT, move || {
                                if config.ai_status.get_untracked() == DELETE_FAILED
                                    && config.editing.get_untracked() == id
                                {
                                    config.remove_entry(ui, id, "pro.config.forgotten");
                                }
                            })
                            .bg(TINT),
                        )
                    },
                ))
                .child(rule())
                .child(when(
                    move || config.catalog.with(|c| !c.entries.is_empty()),
                    move || model_row(ui, Tab::Chat),
                ))
                .child(note("pro.config.usage"))
                .child(note("pro.config.privacy"))
        }))
        .child(rule().mt(px(12.)))
        .child(chat_settings::settings(ui))
}

fn translation_switch(
    title: &'static str,
    detail: &'static str,
    value: Signal<bool>,
    key: &'static str,
) -> View {
    settings::switch_with(title, detail, value, move |enabled| {
        if !enabled {
            Storage::remove_item(key);
        } else if Storage::set_item(key, "true").is_err() {
            show_error(t!("pro.translate"), t!("pro.config.storage"));
            return;
        }
        value.set(enabled);
    })
}

pub(in crate::shell) fn translation_settings(ui: Ui) -> View {
    let config = ui.pro.config;
    let deepl = Form::new(config, Source::DeepL);
    view()
        .gap(px(12.))
        .child(
            row()
                .justify_between()
                .child(
                    text(|| t!("pro.config.engine"))
                        .text_size(px(BODY))
                        .text_color(INK),
                )
                .child(settings::choices(
                    "pro.config.engine",
                    config.deepl,
                    [(false, "pro.config.ai"), (true, "pro.config.api")],
                    move |deepl| {
                        if let Err(error) = config.engine(ui, deepl) {
                            show_error(t!("pro.translate"), t!(error));
                        }
                    },
                )),
        )
        .child(rule())
        .child(when(
            move || !config.deepl.get(),
            move || {
                view().child(
                    when(
                        move || config.catalog.with(|c| !c.entries.is_empty()),
                        move || {
                            view()
                                .gap(px(9.))
                                .child(model_row(ui, Tab::Translate))
                                .child(note("pro.config.translate_hint"))
                        },
                    )
                    .otherwise(|| note("pro.config.need_instance")),
                )
            },
        ))
        .child(when(config.deepl, move || {
            view()
                .gap(px(9.))
                .child(deepl.view(ui))
                .child(note("pro.config.api_privacy"))
        }))
        .child(
            view()
                .child(rule())
                .child(translation_switch(
                    "pro.config.auto_fill",
                    "pro.config.auto_fill.detail",
                    config.auto_fill,
                    AUTO_FILL,
                ))
                .child(rule())
                .child(translation_switch(
                    "pro.config.auto_translate",
                    "pro.config.auto_translate.detail",
                    config.auto_translate,
                    AUTO_TRANSLATE,
                )),
        )
        .child(rule())
        .child(book::cache_settings(ui))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_is_bound_to_service_and_full_endpoint() {
        let mut connection = Connection {
            endpoint: "https://example.com/tenant-a".into(),
            model: "model-a".into(),
        };
        let first = connection.account(Source::Ai(0));
        assert_eq!(first.len(), 67);
        assert_ne!(first, connection.account(Source::DeepL));
        assert!(!first.contains("example.com"));
        connection.model = "model-b".into();
        assert_eq!(first, connection.account(Source::Ai(0)));
        connection.endpoint = "https://example.com/tenant-b".into();
        assert_ne!(first, connection.account(Source::Ai(0)));
    }

    #[test]
    fn connection_validation_precedes_storage() {
        let mut connection = Connection {
            endpoint: "https://example.com/v2/translate".into(),
            model: String::new(),
        };
        assert!(connection.validate(true).is_ok());
        assert_eq!(connection.validate(false), Err("pro.error.model"));
        for url in [
            "https://user:pass@example.com",
            "https://example.com/?key=abc",
            "http://example.com",
        ] {
            connection.endpoint = url.into();
            assert_eq!(connection.validate(true), Err("pro.error.endpoint"));
        }
    }
}
