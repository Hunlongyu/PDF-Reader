//! Window-scoped, persisted HTTP proxy. Test the draft without committing it.
use super::view::{primary, small_action};
use super::*;
use crate::proxy::Proxy;

#[derive(Clone, Copy)]
pub(super) struct Settings {
    pub(super) current: Signal<Proxy>,
}

impl Settings {
    pub(super) fn new() -> Self {
        Self {
            current: signal(Proxy::saved()),
        }
    }

    fn save(self, value: Proxy) -> Result<(), &'static str> {
        let json = serde_json::to_string(&value).map_err(|_| "pro.config.storage")?;
        Storage::set_item(Proxy::KEY, json).map_err(|_| "pro.config.storage")?;
        self.current.set(value);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    System,
    Direct,
    Manual,
}

fn test_connection(proxy: Proxy) -> Result<(), &'static str> {
    const TARGET: &str = "https://huggingface.co/";
    const FAILED: &str = "pro.proxy.failed";
    let tls = native_tls::TlsConnector::new().map_err(|_| FAILED)?;
    let builder = ureq::builder()
        .tls_connector(Arc::new(tls))
        .https_only(true)
        .timeout(Duration::from_secs(15))
        .redirects(0);
    let response = proxy
        .configure(builder, TARGET)?
        .build()
        .head(TARGET)
        .call()
        .map_err(|_| FAILED)?;
    if !(200..400).contains(&response.status()) {
        return Err(FAILED);
    }
    Ok(())
}

pub(in crate::shell) fn proxy_settings(ui: Ui) -> View {
    let settings = ui.pro.proxy;
    let (selected, value) = match settings.current.get_untracked() {
        Proxy::System => (Mode::System, String::new()),
        Proxy::Direct => (Mode::Direct, String::new()),
        Proxy::Manual(addr) => (Mode::Manual, addr),
    };
    let mode = signal(selected);
    let address = signal(value);
    let checking = signal(false);
    let status = signal(None::<&'static str>);
    let draft = move || match mode.get() {
        Mode::System => Ok(Proxy::System),
        Mode::Direct => Ok(Proxy::Direct),
        Mode::Manual => Proxy::manual(&address.get()),
    };
    let save = move || {
        status.set(Some(match draft().and_then(|value| settings.save(value)) {
            Ok(()) => "pro.config.saved",
            Err(error) => error,
        }));
    };
    let test = move || {
        if checking.get() {
            return;
        }
        let proxy = match draft() {
            Ok(value) => value,
            Err(error) => {
                status.set(Some(error));
                return;
            }
        };
        checking.set(true);
        status.set(Some("pro.config.testing"));
        spawn(async move {
            let result = blocking(move || test_connection(proxy))
                .await
                .unwrap_or(Err("pro.proxy.failed"));
            checking.set(false);
            status.set(Some(match result {
                Ok(()) if draft().as_ref() == Ok(&settings.current.get_untracked()) => {
                    "pro.proxy.connected"
                }
                Ok(()) => "pro.config.connected_unsaved",
                Err(key) => key,
            }));
        });
    };
    view()
        .gap(px(14.))
        .child(
            row()
                .gap(px(10.))
                .justify_between()
                .child(
                    text(|| t!("pro.proxy.mode"))
                        .text_size(px(HEADING))
                        .text_color(INK),
                )
                .child(
                    settings::choices(
                        "pro.proxy.mode",
                        mode,
                        [
                            (Mode::System, "pro.proxy.system"),
                            (Mode::Direct, "pro.proxy.direct"),
                            (Mode::Manual, "pro.proxy.manual"),
                        ],
                        move |next| {
                            mode.set(next);
                            status.set(None);
                        },
                    )
                    .disabled(checking),
                ),
        )
        .child(when(
            move || mode.get() == Mode::Manual,
            move || {
                row()
                    .gap(px(10.))
                    .child(
                        text(|| t!("pro.proxy.address"))
                            .text_size(px(BODY))
                            .text_color(SUBTLE),
                    )
                    .child(
                        field()
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(34.))
                            .label(|| t!("pro.proxy.address"))
                            .placeholder("http://127.0.0.1:7890")
                            .spell_check(false)
                            .value(address)
                            .readonly(checking)
                            .on_change(move |v: &str| {
                                address.set(v.to_owned());
                                status.set(None);
                            })
                            .on_submit(move |_: &str| save()),
                    )
            },
        ))
        .child(
            text(|| t!("pro.proxy.scope"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(view().h(px(1.)).bg(LINE))
        .child(
            row()
                .justify_end()
                .gap(px(8.))
                .child(small_action("pro.config.test", test).disabled(checking))
                .child(primary("pro.config.save", save).disabled(checking)),
        )
        .child(
            text(|| t!("pro.proxy.test_info"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(
            text(move || status.get().map_or_else(String::new, |key| t!(key)))
                .text_size(px(CONTROL))
                .text_color(ACCENT),
        )
}
