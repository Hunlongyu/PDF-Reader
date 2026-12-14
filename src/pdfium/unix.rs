use super::*;
use std::{
    ffi::CStr,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
};

#[cfg_attr(target_os = "linux", link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: i32) -> Handle;
    fn dlsym(module: Handle, name: *const c_char) -> Handle;
    fn dlerror() -> *const c_char;
    fn dlclose(module: Handle) -> i32;
    fn pread(fd: i32, buffer: *mut u8, size: usize, offset: i64) -> isize;
}

impl Source {
    pub(super) fn handle(file: &File) -> Handle {
        // PDFium only echoes this opaque value. It is never dereferenced.
        std::ptr::without_provenance_mut(file.as_raw_fd() as usize)
    }

    pub(super) unsafe fn read(file: Handle, offset: u64, buffer: *mut u8, size: u64) -> bool {
        if offset > i64::MAX as u64 || size > i64::MAX as u64 - offset {
            return false;
        }
        let mut done = 0;
        while done < size as usize {
            let read = unsafe {
                pread(
                    file.addr() as i32,
                    buffer.add(done),
                    size as usize - done,
                    offset as i64 + done as i64,
                )
            };
            if read < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
            {
                continue;
            }
            if read <= 0 {
                return false;
            }
            done += read as usize;
        }
        true
    }
}

impl Module {
    pub(super) fn load() -> Result<Self, PdfError> {
        #[cfg(not(test))]
        let exe = std::env::current_exe()
            .map_err(|e| PdfError::with_detail("pdf.app_path", e.to_string()))?;
        #[cfg(all(not(test), target_os = "linux"))]
        let path = exe.with_file_name("libpdfium.so");
        #[cfg(all(not(test), target_os = "macos"))]
        let path = exe
            .parent()
            .and_then(Path::parent)
            .ok_or("pdf.app_dir")?
            .join("Frameworks/libpdfium.dylib");
        #[cfg(all(test, target_os = "linux"))]
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "runtime/linux-{}/libpdfium.so",
            std::env::consts::ARCH
        ));
        #[cfg(all(test, target_os = "macos"))]
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/macos/libpdfium.dylib");
        if !path.is_absolute() {
            return Err("pdf.app_dir".into());
        }
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "pdf.app_path")?;
        const RTLD_NOW: i32 = 0x2;
        // macOS uses 0x4 for LOCAL, which would mean NOLOAD on Linux.
        const RTLD_LOCAL: i32 = if cfg!(target_os = "macos") { 0x4 } else { 0 };
        let raw = unsafe { dlopen(path.as_ptr(), RTLD_NOW | RTLD_LOCAL) };
        if raw.is_null() {
            let err = unsafe { dlerror() };
            if err.is_null() {
                return Err("pdf.load_dll".into());
            }
            let detail = unsafe { CStr::from_ptr(err) }
                .to_string_lossy()
                .into_owned();
            return Err(PdfError::with_detail("pdf.load_dll", detail));
        }
        Ok(Self(raw))
    }

    pub(super) unsafe fn symbol(&self, name: *const c_char) -> Handle {
        unsafe { dlsym(self.0, name) }
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { dlclose(self.0) };
    }
}
