use super::*;
use Tab::{Chat, Translate};

fn migrated() -> Catalog {
    Catalog::decode(None, || {
        Some(r#"{"endpoint":"https://api.deepseek.com","model":"ds"}"#.into())
    })
}

fn openai() -> Instance {
    Instance::new(
        7,
        "OpenAI".into(),
        Connection {
            endpoint: "https://api.openai.com/v1".into(),
            model: "gpt".into(),
        },
    )
}

fn model(id: u64, name: &str) -> Choice {
    Choice {
        id,
        model: Some(name.into()),
    }
}

fn selected(catalog: &Catalog, tab: Tab) -> (u64, &str) {
    let (instance, model) = catalog.resolve(tab).unwrap();
    (instance.id, model)
}

fn reload(catalog: &Catalog) -> Catalog {
    let saved = serde_json::to_string(catalog).unwrap();
    Catalog::decode(Some(&saved), || {
        panic!("saved catalog must supersede legacy settings")
    })
}

#[test]
fn document_models_restore_only_used_tools_and_keep_global_defaults() {
    let mut catalog = migrated();
    catalog.save(openai()).unwrap();
    let defaults = PanelModels {
        chat: Some(Choice::default_for(7)),
        translation: Some(Choice::default_for(0)),
        deepl: true,
        chat_revision: 4,
        ..Default::default()
    };
    let mut a = PanelModels {
        chat: Some(model(0, "ds-chat")),
        translation: Some(model(7, "translate")),
        used_chat: true,
        chat_revision: 1,
        ..Default::default()
    };
    let first = defaults.clone().for_document(Some(a.clone()));
    first.apply(&mut catalog);
    assert_eq!(selected(&catalog, Chat), (0, "ds-chat"));
    assert_eq!(first.chat_revision, 1);
    assert!(first.deepl);
    a.used_translation = true;
    let second = defaults.clone().for_document(Some(a.clone()));
    second.apply(&mut catalog);
    assert!(!second.deepl);
    assert_eq!(selected(&catalog, Translate), (7, "translate"));
    defaults.clone().for_document(None).apply(&mut catalog);
    assert_eq!(selected(&catalog, Chat), (7, "gpt"));
    assert_eq!(selected(&catalog, Translate), (0, "ds"));
    a.settings_revision = 1;
    let changed = defaults.for_document(Some(a));
    changed.apply(&mut catalog);
    assert_eq!(selected(&catalog, Chat), (7, "gpt"));
    assert_eq!(changed.chat_revision, 4);
    assert!(changed.deepl);
}

#[test]
fn legacy_settings_preserve_both_tools_and_keyring_names() {
    let catalog = reload(&migrated());
    assert_eq!(selected(&catalog, Chat), (0, "ds"));
    assert_eq!(selected(&catalog, Translate), (0, "ds"));
    let instance = catalog.find(0).unwrap();
    assert_eq!(instance.name, "DeepSeek");
    assert_eq!(
        instance.connection.account(Source::Ai(0)),
        "ai-a34e2a4708ed1c61008a151688838dcf1c44d4e7f08054633e72ba7c0b16cfc1"
    );
    let deepl = Connection {
        endpoint: "https://api-free.deepl.com/v2/translate".into(),
        model: String::new(),
    };
    assert_eq!(
        deepl.account(Source::DeepL),
        "deepl-6c536ffe02ae95e2711c0b90b07bf623cdea301a785b414f3f9cef2bb80623c1"
    );
}

#[test]
fn removing_last_instance_does_not_revive_legacy_settings() {
    let mut catalog = migrated();
    catalog.remove(0);
    let catalog = reload(&catalog);
    assert!(catalog.entries.is_empty());
    assert!(catalog.chat.is_none() && catalog.translation.is_none());
}

#[test]
fn tools_persist_independent_instances_and_model_overrides() {
    let mut catalog = migrated();
    catalog.save(openai()).unwrap();
    catalog.select(Chat, Choice::default_for(7)).unwrap();
    let mut catalog = reload(&catalog);
    assert_eq!(selected(&catalog, Chat), (7, "gpt"));
    assert_eq!(selected(&catalog, Translate), (0, "ds"));

    catalog.select(Translate, model(7, "custom")).unwrap();
    catalog.select(Chat, model(7, "gpt")).unwrap();
    let mut updated = openai();
    updated.connection.model = "new-default".into();
    catalog.save(updated).unwrap();
    let catalog = reload(&catalog);
    assert_eq!(selected(&catalog, Chat), (7, "new-default"));
    assert_eq!(selected(&catalog, Translate), (7, "custom"));
}

#[test]
fn endpoint_change_resets_only_choices_for_that_instance() {
    let mut catalog = migrated();
    catalog.save(openai()).unwrap();
    catalog.select(Chat, model(7, "custom")).unwrap();
    catalog.select(Translate, model(0, "ds-custom")).unwrap();
    let mut changed = openai();
    changed.connection.endpoint = "https://example.com/v1".into();
    catalog.save(changed).unwrap();
    assert_eq!(selected(&catalog, Chat), (7, "gpt"));
    assert_eq!(selected(&catalog, Translate), (0, "ds-custom"));
}

#[test]
fn duplicate_names_are_rejected_and_deletion_never_reroutes() {
    let mut catalog = migrated();
    let mut duplicate = openai();
    duplicate.name = "DEEPSEEK".into();
    assert_eq!(catalog.save(duplicate), Err("pro.error.duplicate"));
    assert!(catalog.find(7).is_none());
    catalog.save(openai()).unwrap();
    catalog.select(Chat, Choice::default_for(7)).unwrap();
    catalog.remove(0);
    let mut catalog = reload(&catalog);
    assert_eq!(
        catalog.select(Chat, Choice::default_for(0)),
        Err("pro.error.instance")
    );
    assert_eq!(selected(&catalog, Chat), (7, "gpt"));
    assert!(catalog.choice(Translate).is_none());
}

#[test]
fn revisiting_an_endpoint_keeps_each_keyring_target_once_for_removal() {
    let mut catalog = Catalog::default();
    let mut changed = openai();
    let original = changed.connection.account(Source::Ai(7));
    catalog.save(openai()).unwrap();
    changed.connection.endpoint = "https://example.com/v1".into();
    let other = changed.connection.account(Source::Ai(7));
    catalog.save(changed).unwrap();
    let mut catalog = reload(&catalog);
    assert!(catalog.find(7).unwrap().accounts().contains(&original));
    catalog.save(openai()).unwrap();
    let accounts = catalog.find(7).unwrap().accounts();
    assert_eq!(accounts.len(), 2);
    assert!(accounts.contains(&original) && accounts.contains(&other));
}

#[test]
fn credentials_follow_the_instance_and_exact_url_but_not_the_model() {
    let mut connection = openai().connection;
    let account = connection.account(Source::Ai(7));
    for other in [Source::Ai(0), Source::Ai(8), Source::DeepL] {
        assert_ne!(account, connection.account(other));
    }
    connection.model = "another".into();
    assert_eq!(account, connection.account(Source::Ai(7)));
    connection.endpoint.push_str("/chat/completions");
    assert_ne!(account, connection.account(Source::Ai(7)));
}
