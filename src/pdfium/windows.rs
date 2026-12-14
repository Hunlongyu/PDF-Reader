use super::*;
use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: Handle, flags: u32) -> Handle;
    fn FreeLibrary(module: Handle) -> i32;
    fn GetProcAddress(module: Handle, name: *const c_char) -> Handle;
    fn SetFilePointerEx(file: Handle, offset: i64, position: *mut i64, origin: u32) -> i32;
    fn ReadFile(
        file: Handle,
        buffer: *mut u8,
        size: u32,
        read: *mut u32,
        overlapped: Handle,
    ) -> i32;
}

impl Source {
    pub(super) fn handle(file: &File) -> Handle {
        file.as_raw_handle()
    }

    pub(super) unsafe fn read(file: Handle, offset: u32, buffer: *mut u8, size: u32) -> bool {
        // A single worker owns this synchronous handle.
        let mut read = 0;
        unsafe {
            SetFilePointerEx(file, i64::from(offset), null_mut(), 0) != 0
                && ReadFile(file, buffer, size, &mut read, null_mut()) != 0
                && read == size
        }
    }
}

impl Module {
    pub(super) fn load() -> Result<Self, PdfError> {
        #[cfg(not(test))]
        let path = std::env::current_exe()
            .map_err(|e| PdfError::with_detail("pdf.app_path", e.to_string()))?
            .with_file_name("pdfium.dll");
        #[cfg(test)]
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(if cfg!(target_arch = "aarch64") {
            "runtime/win-arm64/pdfium.dll"
        } else {
            "runtime/win-x64/pdfium.dll"
        });
        if !path.is_absolute() {
            return Err("pdf.app_dir".into());
        }
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
        let raw = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), 0x100 | 0x800) };
        if raw.is_null() {
            return Err(PdfError::with_detail(
                "pdf.load_dll",
                std::io::Error::last_os_error().to_string(),
            ));
        }
        Ok(Self(raw))
    }

    pub(super) unsafe fn symbol(&self, name: *const c_char) -> Handle {
        unsafe { GetProcAddress(self.0, name) }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}
