use super::*;
use crate::web_url::WebUrl;
use nsh_core::{DialogButton, DialogButtonStyle};

pub(super) const ENGINE_KEY: &str = "reader.search_engine";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Engine {
    pub key: &'static str,
    pub name: &'static str,
    endpoint: &'static str,
    param: &'static str,
}

pub(super) const ENGINES: [Engine; 3] = [
    Engine {
        key: "bing",
        name: "engine.bing",
        endpoint: "https://www.bing.com/search",
        param: "q",
    },
    Engine {
        key: "baidu",
        name: "engine.baidu",
        endpoint: "https://www.baidu.com/s",
        param: "wd",
    },
    Engine {
        key: "google",
        name: "engine.google",
        endpoint: "https://www.google.com/search",
        param: "q",
    },
];

impl Engine {
    pub(super) fn from_key(key: Option<&str>) -> Self {
        ENGINES
            .into_iter()
            .find(|e| Some(e.key) == key)
            .unwrap_or(ENGINES[0])
    }

    // A PDF may contain URLs or query syntax. Treat the entire selection as
    // one parameter on a known HTTPS endpoint, never as a destination.
    fn url(self, selection: &str) -> Result<String, &'static str> {
        const TOO_LONG: &str = "web.too_long";
        let mut query = String::new();
        for part in selection.split_whitespace() {
            if query.len() + part.len() > nsh_core::open_url::MAX_URL_LEN {
                return Err(TOO_LONG);
            }
            if !query.is_empty() {
                query.push(' ');
            }
            query.push_str(part);
        }
        if query.is_empty() {
            return Err("web.empty_selection");
        }
        let url = url::Url::parse_with_params(self.endpoint, [(self.param, query)])
            .map_err(|_| "web.invalid_query")?;
        if url.as_str().len() > nsh_core::open_url::MAX_URL_LEN {
            return Err(TOO_LONG);
        }
        Ok(url.into())
    }

    pub(super) fn search(self, selection: &str) {
        open_external(self.url(selection), "web.search_error");
    }
}

pub(super) fn open_link(raw: &str) {
    let url = WebUrl::document(raw)
        .map(|link| link.as_str().to_owned())
        .ok_or("web.invalid_link");
    open_external(url, "web.link_error");
}

fn open_external(url: Result<String, &'static str>, error_title: &'static str) {
    spawn(async move {
        let message = match url {
            Ok(url) => {
                let mail = url.starts_with("mailto:");
                if open_url(url).await {
                    return;
                }
                if mail {
                    "web.mail_error"
                } else {
                    "web.browser_error"
                }
            }
            Err(message) => message,
        };
        let _ = nsh_core::element::dialog(AlertDialogRequest {
            id: 0,
            title: Some(t!(error_title)),
            message: Some(t!(message)),
            buttons: vec![DialogButton {
                text: t!("web.ok"),
                style: DialogButtonStyle::Default,
            }],
            cancelable: true,
            sheet: false,
            input: None,
        })
        .await;
    });
}

pub(super) fn menu(ui: Ui) -> Overlay {
    let focused = signal(None::<usize>);
    let items: &'static [_] = if ui.selection_menu.get().is_some_and(|(_, image)| image) {
        &[(Icon::Copy, "selection.copy_image", "copyImage")]
    } else {
        &[
            (Icon::Copy, "selection.copy", "copy"),
            (Icon::SmartCopy, "selection.smart_copy", "smartCopy"),
            (Icon::Search, "selection.find", "findSelection"),
            (Icon::Search, "selection.search", "searchSelection"),
            #[cfg(feature = "pro")]
            (Icon::Translate, "pro.translate", "translate"),
            #[cfg(feature = "pro")]
            (Icon::Sparkles, "pro.ask", "askAi"),
        ]
    };
    let choose = move |i: usize| {
        ui.selection_menu.set(None);
        match items[i].2 {
            "findSelection" => ui.start_find(),
            #[cfg(feature = "pro")]
            "askAi" => ui.use_selection(panel::Tab::Chat),
            #[cfg(feature = "pro")]
            "translate" => ui.use_selection(panel::Tab::Translate),
            command => ui.send(command),
        }
    };
    for (key, step, initial) in [("down", 1, 0), ("up", items.len() - 1, items.len() - 1)] {
        on_key(key, move |_| {
            focused.set(Some(
                focused.get().map_or(initial, |i| (i + step) % items.len()),
            ));
        });
    }
    on_key("enter", move |_| {
        if let Some(i) = focused.get() {
            choose(i);
        }
    });
    overlay()
        .anchor_point(move || ui.selection_menu.get().unwrap_or_default().0)
        .align(Align::Start)
        .offset(px(3.))
        .margin(px(6.))
        .on_press_outside(move |_: &Point<Points>| ui.selection_menu.set(None))
        .on_cancel(move || ui.selection_menu.set(None))
        .child(
            popup::menu(if items.len() > 1 { 238. } else { 166. }).children(
                items
                    .iter()
                    .copied()
                    .enumerate()
                    .map(move |(i, (glyph, title, action))| {
                        let title = t!(title);
                        let hint = match action {
                            "searchSelection" => t!(ui.engine.get().name),
                            "copy" => t!("selection.copy_key"),
                            "smartCopy" => t!("selection.smart_copy_key"),
                            "findSelection" => t!("selection.find_key"),
                            _ => String::new(),
                        };
                        let mut item = popup::menu_item(focused, i)
                            .label(format!("{title} {hint}"))
                            .on_press(move || choose(i))
                            .child(icon(glyph, 17., SUBTLE))
                            .child(
                                text(title)
                                    .ml(px(11.))
                                    .flex_1()
                                    .text_size(px(CONTROL))
                                    .text_color(INK),
                            )
                            .child(text(hint).text_size(px(CONTROL)).text_color(SUBTLE));
                        if action == "searchSelection" {
                            item = item.child(icon(Icon::External, 15., SUBTLE).ml(px(3.)));
                        }
                        item
                    }),
            ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_only_a_query_parameter() {
        let text = "  HTTPS证书\r\n C++ &test=1 #??? https://example.org/中文%  ";
        for (key, endpoint, param) in [
            ("bing", "https://www.bing.com/search", "q"),
            ("baidu", "https://www.baidu.com/s", "wd"),
            ("google", "https://www.google.com/search", "q"),
        ] {
            let url = Engine::from_key(Some(key)).url(text).unwrap();
            nsh_core::open_url::check_url(&url).unwrap();
            let url = url::Url::parse(&url).unwrap();
            assert_eq!(&url[..url::Position::AfterPath], endpoint);
            assert!(url.fragment().is_none());
            assert_eq!(
                url.query_pairs().collect::<Vec<_>>(),
                vec![(
                    param.into(),
                    "HTTPS证书 C++ &test=1 #??? https://example.org/中文%".into()
                )]
            );
        }
    }

    #[test]
    fn invalid_engine_falls_back_and_oversized_queries_are_not_truncated() {
        let engine = Engine::from_key(None);
        assert_eq!(engine.key, "bing");
        assert_eq!(Engine::from_key(Some("https://example.org")), engine);
        assert!(engine.url(" \n\t ").is_err());
        assert!(engine.url(&"文".repeat(2000)).is_err());
    }
}
