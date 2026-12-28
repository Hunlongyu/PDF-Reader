#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod i18n;
mod layout;
#[cfg(feature = "pro")]
mod ocr;
mod paint;
mod pdfium;
mod perf;
mod printing;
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

/// Return unused heap pages after document work has settled.
#[cfg(windows)]
fn release_idle_heap() {
    use windows::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
    };
    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: None requests the process heaps. The versioned structure
    // remains valid for the call. Reclaiming unused pages is best effort.
    unsafe {
        let _ = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const info).cast()),
            std::mem::size_of_val(&info),
        );
    }
}

fn main() -> std::process::ExitCode {
    if renderer::is_child() {
        return renderer::serve();
    }
    #[cfg(feature = "pro")]
    if renderer::ocr::is_child() {
        return renderer::ocr::serve();
    }
    perf::init();
    shell::run()
}
