//! Public AI settings. Only an explicit choice can move a tool to another
//! instance. The two choices and the instance list are saved together.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::hash::{BuildHasher, RandomState};

#[cfg(test)]
mod tests;

const INSTANCES: &str = "reader.pro.instances";
const LEGACY: &str = "reader.pro.ai";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Ai(u64),
    DeepL,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Connection {
    pub(super) endpoint: String,
    pub(super) model: String,
}

impl Connection {
    pub(super) fn validate(&self, deepl: bool) -> Result<(), &'static str> {
        pro_service::validate(&self.endpoint)?;
        if !deepl
            && (self.model.trim().is_empty()
                || self.model.len() > 512
                || self.model.chars().any(char::is_control))
        {
            return Err("pro.error.model");
        }
        Ok(())
    }

    pub(super) fn account(&self, source: Source) -> String {
        Self::account_for(source, &self.digest())
    }

    fn digest(&self) -> String {
        let mut hash = String::with_capacity(64);
        for byte in Sha256::digest(self.endpoint.as_bytes()) {
            write!(&mut hash, "{byte:02x}").unwrap();
        }
        hash
    }

    fn account_for(source: Source, hash: &str) -> String {
        // Preserve the existing OS credential names exactly for the legacy
        // AI instance (id 0) and DeepL. Other instances get distinct keys
        // even if they use the very same URL.
        let prefix = match source {
            Source::DeepL => "deepl-".to_owned(),
            Source::Ai(0) => "ai-".to_owned(),
            Source::Ai(id) => format!("ai-{id:x}-"),
        };
        format!("{prefix}{hash}")
    }

    pub(super) fn suggested_name(&self) -> String {
        let Ok(url) = url::Url::parse(&self.endpoint) else {
            return String::new();
        };
        match url.host_str().unwrap_or_default() {
            "api.openai.com" => "OpenAI".into(),
            "api.deepseek.com" => "DeepSeek".into(),
            host => host.chars().take(48).collect(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Instance {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) connection: Connection,
    // Retain only the digests needed to clean up keys at past addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    previous: Vec<String>,
}

impl Instance {
    pub(super) fn new(id: u64, name: String, connection: Connection) -> Self {
        Self {
            id,
            name,
            connection,
            previous: Vec::new(),
        }
    }

    pub(super) fn accounts(&self) -> Vec<String> {
        let source = Source::Ai(self.id);
        let mut accounts = vec![self.connection.account(source)];
        for hash in &self.previous {
            if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                accounts.push(Connection::account_for(source, hash));
            }
        }
        accounts
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Choice {
    pub(super) id: u64,
    // None follows this instance's default model.
    pub(super) model: Option<String>,
}

impl Choice {
    pub(super) fn default_for(id: u64) -> Self {
        Self { id, model: None }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Catalog {
    pub(super) entries: Vec<Instance>,
    pub(super) chat: Option<Choice>,
    pub(super) translation: Option<Choice>,
}

impl Catalog {
    pub(super) fn load() -> Self {
        Self::decode(Storage::get_item(INSTANCES).as_deref(), || {
            Storage::get_item(LEGACY)
        })
    }

    fn decode(saved: Option<&str>, legacy: impl FnOnce() -> Option<String>) -> Self {
        if let Some(saved) = saved {
            return serde_json::from_str(saved).unwrap_or_default();
        }
        let mut catalog = Self::default();
        if let Some(connection) = legacy().and_then(|s| serde_json::from_str::<Connection>(&s).ok())
        {
            catalog
                .entries
                .push(Instance::new(0, connection.suggested_name(), connection));
            catalog.chat = Some(Choice::default_for(0));
            catalog.translation = Some(Choice::default_for(0));
        }
        catalog
    }

    pub(super) fn persist(&self) -> Result<(), &'static str> {
        Storage::set_item(
            INSTANCES,
            serde_json::to_string(self).expect("public settings"),
        )
        .map_err(|_| "pro.config.storage")?;
        // Retire legacy metadata only once the new catalog is stored.
        Storage::remove_item(LEGACY);
        Ok(())
    }

    pub(super) fn find(&self, id: u64) -> Option<&Instance> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub(super) fn new_id(&self) -> u64 {
        // Do not recycle an id after deletion, even on a fresh settings file.
        loop {
            let id = RandomState::new().hash_one("ai-instance");
            if id != 0 && self.find(id).is_none() {
                return id;
            }
        }
    }

    pub(super) fn choice(&self, tab: Tab) -> Option<&Choice> {
        match tab {
            Tab::Chat => self.chat.as_ref(),
            Tab::Translate => self.translation.as_ref(),
            _ => unreachable!(),
        }
    }

    pub(super) fn resolve(&self, tab: Tab) -> Option<(&Instance, &str)> {
        let choice = self.choice(tab)?;
        let instance = self.find(choice.id)?;
        Some((
            instance,
            choice
                .model
                .as_deref()
                .unwrap_or(&instance.connection.model),
        ))
    }

    pub(super) fn target(&self, tab: Tab) -> Option<(u64, &str, &str)> {
        let (item, model) = self.resolve(tab)?;
        Some((item.id, &item.connection.endpoint, model))
    }

    pub(super) fn select(&mut self, tab: Tab, mut choice: Choice) -> Result<(), &'static str> {
        let instance = self.find(choice.id).ok_or("pro.error.instance")?;
        if choice.model.as_ref() == Some(&instance.connection.model) {
            choice.model = None;
        }
        match tab {
            Tab::Chat => self.chat = Some(choice),
            Tab::Translate => self.translation = Some(choice),
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn save(&mut self, mut item: Instance) -> Result<(), &'static str> {
        item.connection.validate(false)?;
        if item.name.is_empty() {
            item.name = item.connection.suggested_name();
        }
        if item.name.is_empty()
            || item.name.chars().count() > 48
            || item.name.chars().any(char::is_control)
        {
            return Err("pro.error.name");
        }
        if self.entries.iter().any(|other| {
            other.id != item.id && other.name.to_lowercase() == item.name.to_lowercase()
        }) {
            return Err("pro.error.duplicate");
        }
        if self.entries.is_empty() {
            self.chat = Some(Choice::default_for(item.id));
            self.translation = Some(Choice::default_for(item.id));
        }
        if let Some(previous) = self.entries.iter_mut().find(|entry| entry.id == item.id) {
            item.previous = previous.previous.clone();
            // A model from the old service may not exist at the new address.
            if previous.connection.endpoint != item.connection.endpoint {
                let current = item.connection.digest();
                item.previous.retain(|hash| hash != &current);
                item.previous.push(previous.connection.digest());
                for choice in [&mut self.chat, &mut self.translation]
                    .into_iter()
                    .flatten()
                {
                    if choice.id == item.id {
                        choice.model = None;
                    }
                }
            }
            *previous = item;
        } else {
            self.entries.push(item);
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, id: u64) {
        self.entries.retain(|item| item.id != id);
        for choice in [&mut self.chat, &mut self.translation] {
            if choice.as_ref().is_some_and(|c| c.id == id) {
                *choice = None;
            }
        }
    }
}
