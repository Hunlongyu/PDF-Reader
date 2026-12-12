#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod i18n;
mod layout;
mod paint;
mod pdfium;
mod perf;
mod protocol;
mod renderer;
mod shell;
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
