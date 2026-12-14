#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod i18n;
mod layout;
#[cfg(feature = "pro")]
mod ocr;
mod paint;
mod pdfium;
mod perf;
#[cfg(feature = "pro")]
mod pro_keys;
#[cfg(feature = "pro")]
mod pro_service;
mod protocol;
#[cfg(feature = "pro")]
mod proxy;
mod renderer;
mod shell;
mod smart_copy;
mod typography;
#[cfg(windows)]
mod update;
mod viewport;
mod web_url;
mod worker;

fn main() -> std::process::ExitCode {
    if renderer::is_child() {
        return renderer::serve();
    }
    perf::init();
    shell::run()
}
