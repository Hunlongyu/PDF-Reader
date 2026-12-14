//! NSH owns the active language. Its Rust elements and our native surface
//! share a single catalog, including the language fallback rules.
use nsh_core::{
    element::{locale, locale_settings},
    i18n::{Translations, set_locale},
    platform::Locale,
    storage::Storage,
};
use std::sync::LazyLock;

const LANGUAGE_KEY: &str = "reader.language";
const DICTIONARY: &str = concat!(
    r#"{"zh":"#,
    include_str!("../locales/zh.json"),
    r#","en":"#,
    include_str!("../locales/en.json"),
    "}"
);
pub static TRANSLATIONS: LazyLock<Translations> = LazyLock::new(|| {
    #[cfg(feature = "pro")]
    let combined = pro_catalog(DICTIONARY);
    #[cfg(feature = "pro")]
    let dictionary = combined.as_str();
    #[cfg(not(feature = "pro"))]
    let dictionary = DICTIONARY;
    #[cfg(target_os = "macos")]
    let catalog = dictionary
        .replace("Ctrl", "Cmd")
        .replace("Alt+", "Option+")
        .replace("Alt +", "Option +");
    #[cfg(target_os = "linux")]
    let catalog = dictionary
        .replace("资源管理器", "文件管理器")
        .replace("File Explorer", "File Manager");
    #[cfg(unix)]
    let dictionary = catalog.as_str();
    Translations::from_json(dictionary).expect("Invalid embedded PDF Reader translations")
});

#[cfg(feature = "pro")]
fn pro_catalog(base: &str) -> String {
    use std::collections::BTreeMap;
    type Catalog = BTreeMap<String, BTreeMap<String, String>>;
    let mut merged: Catalog = serde_json::from_str(base).unwrap();
    for extra in [
        include_str!("../locales/pro.json"),
        include_str!("../locales/pro-settings.json"),
    ] {
        for (language, labels) in serde_json::from_str::<Catalog>(extra).unwrap() {
            let entries = merged.get_mut(&language).unwrap();
            for (key, value) in labels {
                assert!(key.starts_with("pro."));
                assert!(entries.insert(key, value).is_none());
            }
        }
    }
    serde_json::to_string(&merged).unwrap()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    System,
    Chinese,
    English,
}

impl Language {
    fn from_key(value: Option<&str>) -> Self {
        match value {
            Some("zh") => Self::Chinese,
            Some("en") => Self::English,
            _ => Self::System,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Chinese => "zh",
            Self::English => "en",
        }
    }

    fn apply(self) {
        set_locale(match self {
            Self::System => None,
            Self::Chinese => Locale::parse("zh-CN"),
            Self::English => Some(Locale::EN_US),
        });
    }

    pub fn restore() -> Self {
        let language = Self::from_key(Storage::get_item(LANGUAGE_KEY).as_deref());
        language.apply();
        language
    }

    pub fn select(self) {
        self.apply();
        let _ = Storage::set_item(LANGUAGE_KEY, self.key());
    }
}

// Native drawing happens outside NSH's reactive runtime. Resolve the same
// preferred language as t! in a reactive prop, never in a PDF worker or frame.
pub fn display_locale() -> Locale {
    TRANSLATIONS
        .pick(locale_settings().languages.iter())
        .unwrap_or_else(locale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn language_preferences_are_stable_and_unknown_values_follow_windows() {
        for language in [Language::System, Language::Chinese, Language::English] {
            assert_eq!(Language::from_key(Some(language.key())), language);
        }
        for invalid in [None, Some(""), Some("unknown")] {
            assert_eq!(Language::from_key(invalid), Language::System);
        }
    }

    #[test]
    fn both_catalogs_have_matching_keys_and_interpolation_variables() {
        let dictionary = DICTIONARY;
        #[cfg(feature = "pro")]
        let dictionary = &pro_catalog(dictionary);
        let catalogs: BTreeMap<String, BTreeMap<String, String>> =
            serde_json::from_str(dictionary).unwrap();
        let (zh, en) = (&catalogs["zh"], &catalogs["en"]);
        assert_eq!(TRANSLATIONS.locales(), ["en", "zh"]);
        assert_eq!(zh.keys().collect::<Vec<_>>(), en.keys().collect::<Vec<_>>());
        fn variables(text: &str) -> Vec<&str> {
            let mut values: Vec<_> = text
                .split("%{")
                .skip(1)
                .map(|rest| rest.split_once('}').unwrap().0)
                .collect();
            values.sort_unstable();
            values
        }
        for (key, value) in zh {
            assert!(
                !value.trim().is_empty() && !en[key].trim().is_empty(),
                "{key}"
            );
            assert_eq!(variables(value), variables(&en[key]), "{key}");
        }
    }

    #[test]
    fn nsh_respects_preferred_languages_and_uses_english_as_fallback() {
        let languages = ["fr-FR", "zh-Hans-CN", "en-US"].map(|tag| Locale::parse(tag).unwrap());
        let picked = TRANSLATIONS.pick(languages).unwrap();
        assert_eq!(picked.language(), "zh");
        for (locale, expected) in [
            (picked.as_str(), "打开 PDF"),
            ("en-GB", "Open PDF"),
            ("de", "Open PDF"),
        ] {
            assert_eq!(
                TRANSLATIONS.translate(locale, "common.open_pdf", &[]),
                expected
            );
        }
    }
}
