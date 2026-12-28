//! Reader-only PDFium bindings. Keep all engine and document objects on one
//! worker thread. No function in this module takes ownership of a PDF file.
mod images;
#[cfg(feature = "pro")]
mod index;
mod links;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
mod word;
use crate::protocol::{DocumentProperties, PageLink, PageMatches, PdfError};
use std::{
    cell::Cell,
    collections::HashSet,
    ffi::{CString, c_char, c_ulong, c_void},
    fs::File,
    path::Path,
    ptr::{null, null_mut},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg(feature = "pro")]
pub(crate) use word::paragraph_from_boxes;

type Handle = *mut c_void;
type Rect = (f32, f32, f32, f32);

type Region = (u32, u32, u32, u32);
pub(crate) enum RenderTarget<'a> {
    Screen(Option<&'a mut Vec<PageLink>>),
    Print { grayscale: bool },
}
const MAX_PIXELS: u32 = 16 * 1024 * 1024; // 64 MiB, including any overscan
const MAX_SIDE: u32 = 1 << 20;
pub(crate) const MAX_RECTS: usize = 8192;
const MAX_PAGE_LINKS: usize = 2048;
pub(crate) const MAX_SELECTION_BOXES: usize = 65_536; // At most 1 MiB of normalized geometry.
pub(crate) const MAX_COPY_CHARS: usize = 1_000_000;
const GRID: i32 = 1 << 20;
const CANCELLED: &str = "pdf.cancelled";
// Give the UI time to submit the next pair of tiles after a frame. Idle
// readers should not pin a parsed page and its decoded PDFium image cache.
const TILE_GRACE: Duration = Duration::from_millis(100);

// The Rust test harness runs tests in parallel. PDFium is process-global.
#[cfg(test)]
pub(crate) static ENGINE_TEST: Mutex<()> = Mutex::new(());

#[repr(C)]
#[derive(Default)]
struct Size {
    w: f32,
    h: f32,
}

#[repr(C)]
#[derive(Default)]
struct FsRectF {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

#[repr(C)]
struct Pause {
    version: i32,
    check: unsafe extern "C" fn(*mut Pause) -> i32,
    user: *const AtomicBool,
}

unsafe extern "C" fn should_pause(pause: *mut Pause) -> i32 {
    // The flag is borrowed until FPDF_RenderPage_Close on the same thread.
    unsafe { (*(*pause).user).load(Ordering::Relaxed) as i32 }
}

// PDFium's unsigned long is 32 bits on Windows and 64 bits on our Unix targets.
#[repr(C)]
struct FileAccess {
    length: c_ulong,
    get_block: unsafe extern "C" fn(Handle, c_ulong, *mut u8, c_ulong) -> i32,
    param: Handle,
}

struct Source {
    access: FileAccess,
    _file: File,
}

impl Source {
    fn new(file: File, length: u64) -> Option<Box<Self>> {
        #[cfg(windows)]
        let length = c_ulong::try_from(length).ok()?;
        Some(Box::new(Self {
            access: FileAccess {
                length,
                get_block: read_block,
                param: Self::handle(&file),
            },
            _file: file,
        }))
    }
}

#[cfg(test)]
static SOURCE_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// PDFium may hand us uninitialized memory. Pass it directly to the OS.
unsafe extern "C" fn read_block(
    file: Handle,
    offset: c_ulong,
    buffer: *mut u8,
    size: c_ulong,
) -> i32 {
    if size == 0 {
        return 1;
    }
    // The document retains the boxed Source until FPDF_CloseDocument returns.
    if buffer.is_null() || !unsafe { Source::read(file, offset, buffer, size) } {
        return 0;
    }
    #[cfg(test)]
    {
        #[cfg(windows)]
        let size = u64::from(size);
        SOURCE_BYTES.fetch_add(size, Ordering::Relaxed);
    }
    1
}

struct Module(Handle);

// The declarations mirror public/fpdf*.h. Resolve every entry before
// initializing the engine, so a mismatched library fails cleanly.
macro_rules! pdfium_api {
    ($(fn $name:ident($($arg:ty),*) $(-> $ret:ty)?;)+) => {
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "system" fn($($arg),*) $(-> $ret)?,)+
        }
        impl Api {
            fn load(module: &Module) -> Result<Self, PdfError> {
                Ok(Self { $($name: {
                    let name = concat!(stringify!($name), "\0");
                    let address = unsafe { module.symbol(name.as_ptr().cast()) };
                    if address.is_null() {
                        return Err(PdfError::with_detail("pdf.missing_symbol", stringify!($name)));
                    }
                    unsafe { std::mem::transmute::<Handle, unsafe extern "system" fn($($arg),*) $(-> $ret)?>(address) }
                },)+ })
            }
        }
    };
}

pdfium_api! {
    fn FPDF_InitLibrary();
    fn FPDF_DestroyLibrary();
    fn FPDF_LoadDocument(*const c_char, *const c_char) -> Handle;
    fn FPDF_LoadCustomDocument(*mut FileAccess, *const c_char) -> Handle;
    fn FPDF_GetLastError() -> c_ulong;
    fn FPDF_CloseDocument(Handle);
    fn FPDF_GetDocPermissions(Handle) -> c_ulong;
    fn FPDF_GetSecurityHandlerRevision(Handle) -> i32;
    fn FPDF_GetFileVersion(Handle, *mut i32) -> i32;
    fn FPDF_GetMetaText(Handle, *const c_char, *mut c_void, c_ulong) -> c_ulong;
    fn FPDF_GetPageCount(Handle) -> i32;
    fn FPDF_GetPageSizeByIndexF(Handle, i32, *mut Size) -> i32;
    fn FPDF_LoadPage(Handle, i32) -> Handle;
    fn FPDF_ClosePage(Handle);
    fn FPDFPage_CountObjects(Handle) -> i32;
    fn FPDFPage_GetObject(Handle, i32) -> Handle;
    fn FPDFPageObj_GetType(Handle) -> i32;
    fn FPDFPageObj_GetMatrix(Handle, *mut [f32; 6]) -> i32;
    fn FPDFFormObj_CountObjects(Handle) -> i32;
    fn FPDFFormObj_GetObject(Handle, c_ulong) -> Handle;
    fn FPDFImageObj_GetImagePixelSize(Handle, *mut u32, *mut u32) -> i32;
    fn FPDFImageObj_GetBitmap(Handle) -> Handle;
    fn FPDFBitmap_GetBuffer(Handle) -> Handle;
    fn FPDFBitmap_GetFormat(Handle) -> i32;
    fn FPDFBitmap_GetWidth(Handle) -> i32;
    fn FPDFBitmap_GetHeight(Handle) -> i32;
    fn FPDFBitmap_GetStride(Handle) -> i32;
    fn FPDFBitmap_CreateEx(i32, i32, i32, Handle, i32) -> Handle;
    fn FPDFBitmap_Destroy(Handle);
    fn FPDF_RenderPageBitmap_Start(Handle, Handle, i32, i32, i32, i32, i32, i32, *mut Pause) -> i32;
    fn FPDF_RenderPage_Continue(Handle, *mut Pause) -> i32;
    fn FPDF_RenderPage_Close(Handle);
    fn FPDF_PageToDevice(Handle, i32, i32, i32, i32, i32, f64, f64, *mut i32, *mut i32) -> i32;
    fn FPDF_DeviceToPage(Handle, i32, i32, i32, i32, i32, i32, i32, *mut f64, *mut f64) -> i32;
    fn FPDFText_LoadPage(Handle) -> Handle;
    fn FPDFText_ClosePage(Handle);
    fn FPDFText_CountChars(Handle) -> i32;
    fn FPDFText_GetLooseCharBox(Handle, i32, *mut FsRectF) -> i32;
    fn FPDFText_GetCharBox(Handle, i32, *mut f64, *mut f64, *mut f64, *mut f64) -> i32;
    fn FPDFText_GetTextIndexFromCharIndex(Handle, i32) -> i32;
    fn FPDFText_GetCharIndexFromTextIndex(Handle, i32) -> i32;
    fn FPDFText_FindStart(Handle, *const u16, c_ulong, i32) -> Handle;
    fn FPDFText_FindClose(Handle);
    fn FPDFText_FindNext(Handle) -> i32;
    fn FPDFText_GetSchResultIndex(Handle) -> i32;
    fn FPDFText_GetSchCount(Handle) -> i32;
    fn FPDFText_CountRects(Handle, i32, i32) -> i32;
    fn FPDFText_GetRect(Handle, i32, *mut f64, *mut f64, *mut f64, *mut f64) -> i32;
    fn FPDFText_GetCharIndexAtPos(Handle, f64, f64, f64, f64) -> i32;
    fn FPDFText_GetText(Handle, i32, i32, *mut u16) -> i32;
    fn FPDFBookmark_GetFirstChild(Handle, Handle) -> Handle;
    fn FPDFBookmark_GetNextSibling(Handle, Handle) -> Handle;
    fn FPDFBookmark_GetTitle(Handle, Handle, c_ulong) -> c_ulong;
    fn FPDFBookmark_GetDest(Handle, Handle) -> Handle;
    fn FPDFBookmark_GetAction(Handle) -> Handle;
    fn FPDFAction_GetType(Handle) -> c_ulong;
    fn FPDFAction_GetDest(Handle, Handle) -> Handle;
    fn FPDFAction_GetURIPath(Handle, Handle, *mut c_void, c_ulong) -> c_ulong;
    fn FPDFDest_GetDestPageIndex(Handle, Handle) -> i32;
    fn FPDFLink_Enumerate(Handle, *mut i32, *mut Handle) -> i32;
    fn FPDFLink_GetAnnotRect(Handle, *mut FsRectF) -> i32;
    fn FPDFLink_GetLinkAtPoint(Handle, f64, f64) -> Handle;
    fn FPDFLink_GetDest(Handle, Handle) -> Handle;
    fn FPDFLink_GetAction(Handle) -> Handle;
    fn FPDFLink_LoadWebLinks(Handle) -> Handle;
    fn FPDFLink_CloseWebLinks(Handle);
    fn FPDFLink_CountWebLinks(Handle) -> i32;
    fn FPDFLink_GetURL(Handle, i32, *mut u16, i32) -> i32;
    fn FPDFLink_GetTextRange(Handle, i32, *mut i32, *mut i32) -> i32;
}

struct Owned(Handle, unsafe extern "system" fn(Handle));
impl Owned {
    fn new(
        raw: Handle,
        close: unsafe extern "system" fn(Handle),
        error: &'static str,
    ) -> Result<Self, PdfError> {
        if raw.is_null() {
            Err(error.into())
        } else {
            Ok(Self(raw, close))
        }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            (self.1)(self.0);
        }
    }
}

pub struct Engine {
    api: Api,
    // Unload the library before releasing the single-engine lock.
    _module: Module,
    _guard: MutexGuard<'static, ()>,
}

impl Engine {
    pub fn new() -> Result<Self, PdfError> {
        static SINGLE_ENGINE: Mutex<()> = Mutex::new(());
        let guard = SINGLE_ENGINE.try_lock().map_err(|_| "pdf.engine_busy")?;
        let module = Module::load()?;
        let api = Api::load(&module)?;
        unsafe {
            (api.FPDF_InitLibrary)();
        }
        Ok(Self {
            api,
            _module: module,
            _guard: guard,
        })
    }

    pub fn open(&self, path: &Path, password: Option<&str>) -> Result<Document<'_>, PdfError> {
        let pass = password
            .map(CString::new)
            .transpose()
            .map_err(|_| PdfError::INVALID_PASSWORD)?;
        let password = pass.as_ref().map_or(null(), |p| p.as_ptr());
        let api = &self.api;
        // File::open shares read, write and delete access on Windows. PDFium's
        // path loader denies delete access, blocking an editor's atomic save.
        const UNREADABLE: &str = "pdf.unreadable";
        let file = File::open(path).map_err(|_| UNREADABLE)?;
        let length = file.metadata().map_err(|_| UNREADABLE)?.len();
        let (raw, source) = if let Some(mut source) = Source::new(file, length) {
            let doc = unsafe { (api.FPDF_LoadCustomDocument)(&mut source.access, password) };
            (doc, Some(source))
        } else {
            // Keep large-file support without truncating a 64-bit length.
            let path = CString::new(path.to_str().ok_or("pdf.path_invalid")?)
                .map_err(|_| "pdf.path_invalid")?;
            (
                unsafe { (api.FPDF_LoadDocument)(path.as_ptr(), password) },
                None,
            )
        };
        if raw.is_null() {
            return Err(match unsafe { (api.FPDF_GetLastError)() } {
                2 => UNREADABLE,
                3 => "pdf.invalid",
                4 => PdfError::PASSWORD,
                5 => "pdf.encryption",
                _ => "pdf.open",
            }
            .into());
        }
        let raw = Owned(raw, api.FPDF_CloseDocument);
        let count = unsafe { (api.FPDF_GetPageCount)(raw.0) };
        if count < 1 {
            return Err("pdf.empty".into());
        }
        if count > 1_000_000 {
            return Err("pdf.too_many_pages".into());
        }
        Ok(Document {
            api,
            tile_page: Cell::new(None),
            raw,
            _source: source,
            bytes: length,
            count: count as usize,
            #[cfg(test)]
            loads: Cell::new(0),
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            (self.api.FPDF_DestroyLibrary)();
        }
    }
}

struct TilePage {
    index: usize,
    full: (u32, u32),
    page: Owned,
    largest_image: (u32, u32),
    deadline: Instant,
}

pub struct Document<'a> {
    api: &'a Api,
    // Rust drops fields in declaration order: FPDF_ClosePage must precede
    // FPDF_CloseDocument even on reload, an early return or disconnection.
    tile_page: Cell<Option<TilePage>>,
    raw: Owned,
    // Both the callback descriptor and its file must outlive FPDF_CloseDocument.
    _source: Option<Box<Source>>,
    bytes: u64,
    count: usize,
    #[cfg(test)]
    loads: Cell<usize>,
}

impl Document<'_> {
    pub fn len(&self) -> usize {
        self.count
    }

    /// PDFium keeps fonts, images and parsed objects until the document closes.
    /// Replace only its handle, leaving the UI's pixels and session state intact.
    #[cfg(windows)]
    pub(super) fn release_cache(&mut self, unchanged: impl FnOnce() -> bool) -> bool {
        let api = self.api;
        if self.tile_page.get_mut().is_some()
            || unsafe { (api.FPDF_GetSecurityHandlerRevision)(self.raw.0) } != -1
        {
            return false;
        }
        // Duplicate the open file, never resolve the path to a different book.
        // Each synchronous read seeks explicitly on the same document thread.
        let Some(mut source) = self
            ._source
            .as_ref()
            .and_then(|s| s._file.try_clone().ok())
            .and_then(|file| Source::new(file, self.bytes))
        else {
            return false;
        };
        let Ok(raw) = Owned::new(
            unsafe { (api.FPDF_LoadCustomDocument)(&mut source.access, null()) },
            api.FPDF_CloseDocument,
            "pdf.open",
        ) else {
            return false;
        };
        if unsafe { (api.FPDF_GetPageCount)(raw.0) } != self.count as i32
            || unsafe { (api.FPDF_GetSecurityHandlerRevision)(raw.0) } != -1
            || !unchanged()
        {
            return false;
        }
        // Close the old handle while its FileAccess is still valid.
        self.raw = raw;
        self._source = Some(source);
        true
    }

    pub fn properties(&self, page: usize) -> DocumentProperties {
        let mut version = 0;
        let ok = unsafe { (self.api.FPDF_GetFileVersion)(self.raw.0, &mut version) };
        DocumentProperties {
            bytes: self.bytes,
            title: self.metadata(c"Title"),
            author: self.metadata(c"Author"),
            created: self.metadata(c"CreationDate"),
            modified: self.metadata(c"ModDate"),
            version: (ok != 0 && version > 0).then_some(version),
            page,
            count: self.count,
            size: self.size(page).ok(),
        }
    }

    fn metadata(&self, key: &std::ffi::CStr) -> String {
        // PDFium reports bytes including the UTF-16 terminator. Ignore oversized
        // fields rather than allocating an unbounded buffer for untrusted data.
        let mut buf = [0u16; 2048];
        let limit = std::mem::size_of_val(&buf) as c_ulong;
        let bytes = unsafe {
            (self.api.FPDF_GetMetaText)(self.raw.0, key.as_ptr(), buf.as_mut_ptr().cast(), limit)
        };
        if bytes <= 2 || bytes > limit || !bytes.is_multiple_of(2) {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..bytes as usize / 2 - 1])
            .replace(char::is_control, " ")
            .trim()
            .to_owned()
    }

    fn index(&self, index: usize) -> Result<i32, PdfError> {
        if index >= self.count {
            return Err("pdf.page_index".into());
        }
        Ok(index as i32)
    }

    pub fn size(&self, index: usize) -> Result<(f32, f32), PdfError> {
        let mut size = Size::default();
        let ok = unsafe {
            (self.api.FPDF_GetPageSizeByIndexF)(self.raw.0, self.index(index)?, &mut size)
        };
        if ok == 0
            || ![size.w, size.h]
                .iter()
                .all(|&v| v.is_finite() && v > 0. && v <= MAX_SIDE as f32)
        {
            return Err("pdf.page_size".into());
        }
        Ok((size.w, size.h))
    }

    fn page(&self, index: usize) -> Result<Owned, PdfError> {
        let page = unsafe { (self.api.FPDF_LoadPage)(self.raw.0, self.index(index)?) };
        #[cfg(test)]
        self.loads.set(self.loads.get() + 1);
        Owned::new(page, self.api.FPDF_ClosePage, "pdf.read_page")
    }

    pub(crate) fn tile_timeout(&mut self, now: Instant) -> Option<Duration> {
        let slot = self.tile_page.get_mut();
        let deadline = slot.as_ref()?.deadline;
        if now >= deadline {
            *slot = None;
            return None;
        }
        Some(deadline - now)
    }

    pub(crate) fn release_tile_page(&self) {
        self.tile_page.set(None);
    }

    #[allow(dead_code)]
    pub fn render(
        &self,
        index: usize,
        full: (u32, u32),
        region: Region,
    ) -> Result<Vec<u8>, PdfError> {
        self.render_cancellable(index, full, region, 0, &AtomicBool::new(false), None)
    }

    pub fn render_cancellable(
        &self,
        index: usize,
        full: (u32, u32),
        region: Region,
        rotation: u8,
        cancel: &AtomicBool,
        links: Option<&mut Vec<PageLink>>,
    ) -> Result<Vec<u8>, PdfError> {
        self.render_to(
            index,
            full,
            region,
            rotation,
            cancel,
            RenderTarget::Screen(links),
        )
    }

    pub(crate) fn print_dpi(&self) -> Option<u32> {
        let flags = unsafe { (self.api.FPDF_GetDocPermissions)(self.raw.0) };
        // PDF permission bit 3 allows printing. From revision 3 onwards
        // bit 12 separately grants high-quality printing.
        if flags & 4 == 0 {
            return None;
        }
        let revision = unsafe { (self.api.FPDF_GetSecurityHandlerRevision)(self.raw.0) };
        Some(if revision >= 3 && flags & 0x800 == 0 {
            150
        } else {
            300
        })
    }

    pub(crate) fn render_to(
        &self,
        index: usize,
        full: (u32, u32),
        region: Region,
        rotation: u8,
        cancel: &AtomicBool,
        target: RenderTarget<'_>,
    ) -> Result<Vec<u8>, PdfError> {
        let (x, y, w, h) = region;
        // Take ownership during rendering. Errors and cancellation drop the
        // entire page and its image cache, never a half-rendered continuation.
        let previous = self.tile_page.take();
        if w == 0
            || h == 0
            || rotation > 3
            || full.0 > MAX_SIDE
            || full.1 > MAX_SIDE
            || w > full.0
            || h > full.1
            || x > full.0 - w
            || y > full.1 - h
            || w > MAX_PIXELS / h
        {
            return Err("pdf.render_area".into());
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let tiled = (w, h) != full;
        let (page, largest_image) =
            match previous.filter(|p| tiled && p.index == index && p.full == full) {
                Some(p) => (p.page, p.largest_image),
                None => {
                    let page = self.page(index)?;
                    let largest = if tiled {
                        self.largest_image(page.0)
                    } else {
                        (0, 0)
                    };
                    (page, largest)
                }
            };
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let image = if rotation % 2 == 1 {
            (largest_image.1, largest_image.0)
        } else {
            largest_image
        };
        let (left, top, width, height) = Self::expand_scan(full, region, image);
        let stride = width as usize * 4;
        let len = stride * height as usize;
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| "pdf.out_of_memory")?;
        data.resize(len, 255u8);
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED.into());
        }
        let api = self.api;
        let mut pause = Pause {
            version: 1,
            check: should_pause,
            user: cancel,
        };
        // The bitmap borrows the Vec until Destroy. Never resize it or expose
        // partially rendered pixels while PDFium still owns the render context.
        let status = unsafe {
            const BGRA: i32 = 4;
            const ANNOT: i32 = 1;
            const LIMITED_IMAGE_CACHE: i32 = 0x200;
            const PRINTING: i32 = 0x800;
            const GRAYSCALE: i32 = 0x08;
            let flags = match target {
                RenderTarget::Print { grayscale } => {
                    PRINTING | if grayscale { GRAYSCALE } else { 0 }
                }
                RenderTarget::Screen(_) => 0,
            };
            let bitmap = Owned::new(
                (api.FPDFBitmap_CreateEx)(
                    width as i32,
                    height as i32,
                    BGRA,
                    data.as_mut_ptr().cast(),
                    stride as i32,
                ),
                api.FPDFBitmap_Destroy,
                "pdf.bitmap",
            )?;
            let mut status = (api.FPDF_RenderPageBitmap_Start)(
                bitmap.0,
                page.0,
                -(left as i32),
                -(top as i32),
                full.0 as i32,
                full.1 as i32,
                i32::from(rotation),
                ANNOT | LIMITED_IMAGE_CACHE | flags,
                &mut pause,
            );
            while status == 1 && !cancel.load(Ordering::Relaxed) {
                status = (api.FPDF_RenderPage_Continue)(page.0, &mut pause);
            }
            (api.FPDF_RenderPage_Close)(page.0);
            status
        };
        if cancel.load(Ordering::Relaxed) || status == 1 {
            return Err(CANCELLED.into());
        }
        if status != 2 {
            return Err("pdf.render".into());
        }
        if region != (left, top, width, height) {
            let start = (y - top) as usize * stride + (x - left) as usize * 4;
            let row = w as usize * 4;
            if stride == row {
                if start != 0 {
                    data.copy_within(start..start + row * h as usize, 0);
                }
            } else {
                for i in 0..h as usize {
                    let src = start + i * stride;
                    data.copy_within(src..src + row, i * row);
                }
            }
            data.truncate(row * h as usize);
            data.shrink_to_fit();
        }
        if let RenderTarget::Screen(Some(out)) = target {
            self.link_rects(page.0, cancel, out);
        }
        if tiled && !cancel.load(Ordering::Relaxed) {
            self.tile_page.set(Some(TilePage {
                index,
                full,
                page,
                largest_image,
                deadline: Instant::now() + TILE_GRACE,
            }));
        }
        Ok(data)
    }

    fn largest_image(&self, page: Handle) -> (u32, u32) {
        let api = self.api;
        let count = unsafe { (api.FPDFPage_CountObjects)(page) };
        let mut largest = (0, 0);
        for i in 0..count.min(16) {
            let (mut iw, mut ih) = (0, 0);
            unsafe {
                let object = (api.FPDFPage_GetObject)(page, i);
                if !object.is_null()
                    && (api.FPDFPageObj_GetType)(object) == 3
                    && (api.FPDFImageObj_GetImagePixelSize)(object, &mut iw, &mut ih) != 0
                    && u64::from(iw) * u64::from(ih) > u64::from(largest.0) * u64::from(largest.1)
                {
                    largest = (iw, ih);
                }
            }
        }
        largest
    }

    // PDFium bases JPEG subsampling on bitmap dimensions, even for a cropped
    // region. For simple scan pages, expand just one axis enough to request
    // the full-page decode level. Limit extra scratch space to 8 MiB.
    fn expand_scan(full: (u32, u32), region: Region, (iw, ih): (u32, u32)) -> Region {
        let (x, y, w, h) = region;
        if iw == 0 || ih == 0 {
            return region;
        }
        let skip = (iw / full.0).min(ih / full.1).max(1).ilog2();
        let need_w = (iw >> skip) / 2 + 1;
        let need_h = (ih >> skip) / 2 + 1;
        if w >= need_w || h >= need_h {
            return region;
        }
        let budget = (w * h + 2 * 1024 * 1024).min(MAX_PIXELS);
        let wide = need_w <= full.0 && need_w <= budget / h;
        let tall = need_h <= full.1 && need_h <= budget / w;
        if wide && (!tall || need_w * h <= need_h * w) {
            (x.min(full.0 - need_w), y, need_w, h)
        } else if tall {
            (x, y.min(full.1 - need_h), w, need_h)
        } else {
            region
        }
    }

    fn text(&self, page: &Owned) -> Result<Owned, PdfError> {
        let text = unsafe { (self.api.FPDFText_LoadPage)(page.0) };
        Owned::new(text, self.api.FPDFText_ClosePage, "pdf.read_text")
    }

    // Use PDFium's own transform in both directions to respect the crop box,
    // nonzero page origins and intrinsic 90/180/270-degree rotations.
    fn device_point(&self, page: Handle, x: f64, y: f64) -> Option<(f32, f32)> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let (mut dx, mut dy) = (0, 0);
        let ok = unsafe {
            (self.api.FPDF_PageToDevice)(page, 0, 0, GRID, GRID, 0, x, y, &mut dx, &mut dy)
        };
        let unit = |n: i32| n.clamp(0, GRID) as f32 / GRID as f32;
        (ok != 0).then(|| (unit(dx), unit(dy)))
    }

    fn page_point(&self, page: Handle, (u, v): (f32, f32)) -> Option<(f64, f64)> {
        if !u.is_finite() || !v.is_finite() {
            return None;
        }
        let pixel = |n: f32| (n.clamp(0., 1.) * GRID as f32).round() as i32;
        let (mut x, mut y) = (0., 0.);
        let ok = unsafe {
            (self.api.FPDF_DeviceToPage)(
                page,
                0,
                0,
                GRID,
                GRID,
                0,
                pixel(u),
                pixel(v),
                &mut x,
                &mut y,
            )
        };
        (ok != 0 && x.is_finite() && y.is_finite()).then_some((x, y))
    }

    fn device_rect(&self, page: Handle, l: f64, t: f64, r: f64, b: f64) -> Option<Rect> {
        if l == r || t == b {
            return None;
        }
        let (x0, y0) = self.device_point(page, l, t)?;
        let (x1, y1) = self.device_point(page, r, b)?;
        (x0 != x1 && y0 != y1).then_some((x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()))
    }

    fn rects(&self, page: Handle, text: Handle, start: i32, len: i32, out: &mut Vec<Rect>) {
        if start < 0 || len <= 0 {
            return;
        }
        let n = unsafe { (self.api.FPDFText_CountRects)(text, start, len) };
        for i in 0..n.min((MAX_RECTS - out.len()) as i32) {
            let (mut l, mut t, mut r, mut b) = (0., 0., 0., 0.);
            let ok =
                unsafe { (self.api.FPDFText_GetRect)(text, i, &mut l, &mut t, &mut r, &mut b) };
            if ok != 0
                && let Some(rect) = self.device_rect(page, l, t, r, b)
            {
                out.push(rect);
            }
        }
    }

    #[cfg(test)]
    pub fn search(&self, index: usize, query: &str) -> Result<Vec<Rect>, PdfError> {
        Ok(self.find(index, query, Default::default())?.rects)
    }

    pub fn find(
        &self,
        index: usize,
        query: &str,
        options: crate::protocol::FindOptions,
    ) -> Result<PageMatches, PdfError> {
        if query.is_empty() {
            return Ok(PageMatches::default());
        }
        if query.len() > 16 * 1024 || query.contains('\0') {
            return Err("pdf.invalid_query".into());
        }
        let page = self.page(index)?;
        let text = self.text(&page)?;
        // Reuse the text page already loaded by Find. No second scan or OCR.
        match unsafe { (self.api.FPDFText_CountChars)(text.0) } {
            0 => return Ok(PageMatches::default()),
            n if n < 0 => return Err("pdf.extract_text".into()),
            _ => {}
        }
        let needle: Vec<_> = query.encode_utf16().chain([0]).collect();
        let api = self.api;
        // FPDF_MATCHCASE and FPDF_MATCHWHOLEWORD are independent bits.
        let flags = c_ulong::from(options.match_case) | (c_ulong::from(options.whole_word) << 1);
        let raw = unsafe { (api.FPDFText_FindStart)(text.0, needle.as_ptr(), flags, 0) };
        let finder = Owned::new(raw, api.FPDFText_FindClose, "pdf.find")?;
        let mut results = PageMatches {
            has_text: true,
            ..Default::default()
        };
        for _ in 0..MAX_RECTS {
            if results.rects.len() == MAX_RECTS || unsafe { (api.FPDFText_FindNext)(finder.0) } == 0
            {
                break;
            }
            let start = unsafe { (api.FPDFText_GetSchResultIndex)(finder.0) };
            let len = unsafe { (api.FPDFText_GetSchCount)(finder.0) };
            let before = results.rects.len();
            self.rects(page.0, text.0, start, len, &mut results.rects);
            if results.rects.len() > before {
                results.groups.push((start, results.rects.len()));
            }
        }
        Ok(results)
    }

    /// Extract just the visible rows. Never retain the text of a whole PDF
    /// or build a second index while running an ordinary Ctrl+F search.
    pub fn previews(
        &self,
        index: usize,
        starts: &[i32],
    ) -> Result<Vec<crate::protocol::Preview>, PdfError> {
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let count = unsafe { (self.api.FPDFText_CountChars)(text.0) }.max(0) as usize;
        Ok(starts
            .iter()
            .map(|&start| {
                let start = start.max(0) as usize;
                let left = start.saturating_sub(5);
                let right = (start + 52).min(count.saturating_sub(1));
                let before = if start > 0 {
                    self.range_text(text.0, left, start - 1).unwrap_or_default()
                } else {
                    String::new()
                };
                // Drop the tail of the preceding line or sentence. Keep
                // the hit's actual offset even if a nearby word repeats.
                let before = before
                    .rsplit(['\n', '\r', '。', '！', '？'])
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches(|c: char| c.is_whitespace() || "，、；：•".contains(c));
                let mut line = before.split_whitespace().collect::<Vec<_>>().join(" ");
                if !line.is_empty() && before.ends_with(char::is_whitespace) {
                    line.push(' ');
                }
                let offset = line.encode_utf16().count() as u32;
                let fragment = self.range_text(text.0, start, right).unwrap_or_default();
                line.push_str(&fragment.split_whitespace().collect::<Vec<_>>().join(" "));
                crate::protocol::Preview { text: line, offset }
            })
            .collect())
    }

    pub(crate) fn check_copy_permission(&self) -> Result<(), PdfError> {
        if unsafe { (self.api.FPDF_GetDocPermissions)(self.raw.0) } & 0x10 == 0 {
            return Err("pdf.no_copy".into());
        }
        Ok(())
    }

    fn char_box(&self, page: Handle, text: Handle, i: i32) -> Option<Rect> {
        // Font bounds include spaces and give punctuation the height of the line.
        let mut rect = FsRectF::default();
        if unsafe { (self.api.FPDFText_GetLooseCharBox)(text, i, &mut rect) } != 0
            && let Some(bounds) = self.device_rect(
                page,
                rect.left.into(),
                rect.top.into(),
                rect.right.into(),
                rect.bottom.into(),
            )
        {
            return Some(bounds);
        }
        // GetCharBox has a different coordinate order than FS_RECTF.
        let (mut l, mut r, mut b, mut t) = (0., 0., 0., 0.);
        if unsafe { (self.api.FPDFText_GetCharBox)(text, i, &mut l, &mut r, &mut b, &mut t) } == 0 {
            return None;
        }
        self.device_rect(page, l, t, r, b)
    }

    /// Preserve every PDFium character index, including zero-area line breaks.
    /// Oversized pages use the point-based selection path instead.
    pub fn selection_boxes(&self, index: usize) -> Result<Option<Vec<Rect>>, PdfError> {
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let count = unsafe { (self.api.FPDFText_CountChars)(text.0) };
        if count < 0 {
            return Err("pdf.read_text".into());
        }
        if count as usize > MAX_SELECTION_BOXES {
            return Ok(None);
        }
        let boxes = (0..count)
            .map(|i| self.char_box(page.0, text.0, i).unwrap_or_default())
            .collect();
        Ok(Some(boxes))
    }

    /// Inclusive indices in the same character array as selection_boxes.
    pub fn copy_range(&self, index: usize, start: usize, end: usize) -> Result<String, PdfError> {
        self.copy_page_range(index, start, Some(end))
    }

    pub fn copy_page_range(
        &self,
        index: usize,
        start: usize,
        end: Option<usize>,
    ) -> Result<String, PdfError> {
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let count = unsafe { (self.api.FPDFText_CountChars)(text.0) };
        if count < 0 {
            return Err("pdf.read_text".into());
        }
        if count == 0 {
            return Ok(String::new());
        }
        self.range_text(text.0, start, end.unwrap_or(count as usize - 1))
    }

    /// No character map or text crosses the thread boundary for interior pages.
    pub fn highlight_part(
        &self,
        index: usize,
        part: crate::protocol::Part,
    ) -> Result<(usize, Vec<Rect>), PdfError> {
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let count = unsafe { (self.api.FPDFText_CountChars)(text.0) };
        if count <= 0 {
            return Ok(Default::default());
        }
        let (pos, start, len) = match part {
            crate::protocol::Part::Full => (0, 0, count),
            crate::protocol::Part::Edge { at, first, anchor } => {
                let Some((x, y)) = self.page_point(page.0, at) else {
                    return Err("pdf.selection".into());
                };
                let hit = unsafe {
                    (self.api.FPDFText_GetCharIndexAtPos)(
                        text.0,
                        x,
                        y,
                        if anchor { 6. } else { 30. },
                        6.,
                    )
                };
                if hit < 0 || hit >= count {
                    return Err("pdf.selection".into());
                }
                if first {
                    (hit, hit, count - hit)
                } else {
                    (hit, 0, hit + 1)
                }
            }
        };
        let mut rects = Vec::new();
        self.rects(page.0, text.0, start, len, &mut rects);
        Ok((pos as usize, rects))
    }

    fn range_text(&self, text: Handle, start: usize, end: usize) -> Result<String, PdfError> {
        let count = unsafe { (self.api.FPDFText_CountChars)(text) };
        if count <= 0 || start > end || end >= count as usize {
            return Err("pdf.selection".into());
        }
        if end - start >= MAX_COPY_CHARS {
            return Err("pdf.selection_limit".into());
        }
        // PDFium character and output text indices may differ. Trim excluded
        // endpoints before GetText and allow space for inserted units and NUL.
        let active = |i: usize| {
            let pos = unsafe { (self.api.FPDFText_GetTextIndexFromCharIndex)(text, i as i32) };
            (pos >= 0).then_some((i, pos as usize))
        };
        let mut chars = start..=end;
        let Some((start, first)) = chars.find_map(active) else {
            return Ok(String::new());
        };
        let (end, last) = chars.rev().find_map(active).unwrap_or((start, first));
        if last < first || last - first >= MAX_COPY_CHARS {
            return Err("pdf.extract_text".into());
        }
        let len = end - start + 1;
        let mut units = vec![0u16; len.max(last - first + 1) + 1];
        let written = unsafe {
            (self.api.FPDFText_GetText)(text, start as i32, len as i32, units.as_mut_ptr())
        };
        if written < 1 || written as usize > units.len() {
            return Err("pdf.extract_text".into());
        }
        Ok(String::from_utf16_lossy(&units[..written as usize - 1]))
    }

    pub fn select(
        &self,
        index: usize,
        from: (f32, f32),
        to: (f32, f32),
    ) -> Result<(String, Vec<Rect>), PdfError> {
        let api = self.api;
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let hit = |point, tolerance: f64| {
            let Some((x, y)) = self.page_point(page.0, point) else {
                return -1;
            };
            unsafe { (api.FPDFText_GetCharIndexAtPos)(text.0, x, y, tolerance, 6.) }
        };
        let (a, b) = (hit(from, 6.), hit(to, 30.));
        if a < 0 || b < 0 {
            return Ok((String::new(), vec![]));
        }
        let start = a.min(b);
        let end = a.max(b);
        let content = self.range_text(text.0, start as usize, end as usize)?;
        let mut rects = Vec::new();
        self.rects(page.0, text.0, start, end - start + 1, &mut rects);
        Ok((content, rects))
    }

    fn destination(&self, mut dest: Handle, action: Handle) -> Option<usize> {
        let api = self.api;
        let doc = self.raw.0;
        unsafe {
            if dest.is_null() {
                const GOTO: c_ulong = 1;
                if action.is_null() || (api.FPDFAction_GetType)(action) != GOTO {
                    return None;
                }
                dest = (api.FPDFAction_GetDest)(doc, action);
            }
            if dest.is_null() {
                return None;
            }
            let page = (api.FPDFDest_GetDestPageIndex)(doc, dest);
            (page >= 0 && (page as usize) < self.count).then_some(page as usize)
        }
    }

    fn link_destination(&self, link: Handle) -> Option<usize> {
        if link.is_null() {
            return None;
        }
        unsafe {
            self.destination(
                (self.api.FPDFLink_GetDest)(self.raw.0, link),
                (self.api.FPDFLink_GetAction)(link),
            )
        }
    }

    // Resolve annotations while the page is open for painting. Plain-text
    // recognition runs separately, after the bitmap reaches the UI.
    fn link_rects(&self, page: Handle, cancel: &AtomicBool, out: &mut Vec<PageLink>) {
        let mut pos = 0;
        let mut remaining = links::URL_BUDGET;
        for _ in 0..MAX_PAGE_LINKS {
            let mut link = null_mut();
            if cancel.load(Ordering::Relaxed)
                || unsafe { (self.api.FPDFLink_Enumerate)(page, &mut pos, &mut link) } == 0
            {
                break;
            }
            let mut r = FsRectF::default();
            if !link.is_null()
                && unsafe { (self.api.FPDFLink_GetAnnotRect)(link, &mut r) } != 0
                && let Some(bounds) = self.device_rect(
                    page,
                    r.left.into(),
                    r.top.into(),
                    r.right.into(),
                    r.bottom.into(),
                )
            {
                let url = if self.link_destination(link).is_some() {
                    None
                } else if let Some(url) = self.annotation_url(link, &mut remaining) {
                    Some(url)
                } else {
                    continue;
                };
                out.push(PageLink { bounds, url });
            }
        }
    }

    pub fn link(&self, index: usize, at: (f32, f32)) -> Option<usize> {
        if !(0.0..=1.0).contains(&at.0) || !(0.0..=1.0).contains(&at.1) {
            return None;
        }
        let page = self.page(index).ok()?;
        let (x, y) = self.page_point(page.0, at)?;
        let link = unsafe { (self.api.FPDFLink_GetLinkAtPoint)(page.0, x, y) };
        self.link_destination(link)
    }

    pub fn outline(&self) -> crate::protocol::Outline {
        let api = self.api;
        let doc = self.raw.0;
        let root = unsafe { (api.FPDFBookmark_GetFirstChild)(doc, null_mut()) };
        let mut stack = vec![(root, 0usize)];
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        // Follow internal destinations only. Cap both traversal and output
        // size, and reject cycles in malformed bookmark graphs.
        while let Some((bookmark, depth)) = stack.pop() {
            if seen.len() == 2000 {
                break;
            }
            if bookmark.is_null() || !seen.insert(bookmark) {
                continue;
            }
            unsafe {
                stack.push(((api.FPDFBookmark_GetNextSibling)(doc, bookmark), depth));
                let child = (api.FPDFBookmark_GetFirstChild)(doc, bookmark);
                stack.push((child, depth + 1));
                let page = self.destination(
                    (api.FPDFBookmark_GetDest)(doc, bookmark),
                    (api.FPDFBookmark_GetAction)(bookmark),
                );
                // A grouping bookmark can have children but no destination.
                if page.is_none() && child.is_null() {
                    continue;
                }
                let mut buf = [0u16; 1024];
                let cap = std::mem::size_of_val(&buf) as c_ulong;
                let n = (api.FPDFBookmark_GetTitle)(bookmark, buf.as_mut_ptr().cast(), cap);
                if !(4..=cap).contains(&n) {
                    continue;
                }
                let title = String::from_utf16_lossy(&buf[..(n / 2 - 1) as usize]);
                let title = title.trim();
                if !title.is_empty() {
                    rows.push((page, title.to_owned(), depth));
                }
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires the platform PDFium library under runtime/"]
    fn renders_pdf_with_native_library() {
        use std::fmt::Write;
        let _exclusive = ENGINE_TEST.lock().unwrap();
        // One page with a red rectangle. No external fonts or sample PDFs needed.
        let commands = "1 0 0 rg 8 8 16 16 re f";
        let stream = format!(
            "<< /Length {} >>\nstream\n{commands}\nendstream",
            commands.len()
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 32 32] /Resources <<>> /Contents 4 0 R >>",
            &stream,
            "<< /Title (PDF Reader) >>",
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut xref = String::from("xref\n0 6\n0000000000 65535 f \n");
        for (i, object) in objects.iter().enumerate() {
            writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
        }
        let offset = pdf.len();
        writeln!(
            pdf,
            "{xref}trailer\n<< /Size 6 /Root 1 0 R /Info 5 0 R >>\nstartxref\n{offset}\n%%EOF"
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("pdf-reader-render-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("阅读 测试.pdf");
        std::fs::write(&path, pdf).unwrap();
        let engine = Engine::new().unwrap();
        SOURCE_BYTES.store(0, Ordering::Relaxed);
        let doc = engine.open(&path, None).unwrap();
        assert!(SOURCE_BYTES.load(Ordering::Relaxed) > 0);
        assert_eq!(doc.len(), 1);
        assert_eq!(doc.properties(0).title, "PDF Reader");
        assert_eq!(doc.size(0).unwrap(), (32., 32.));
        let pixels = doc.render(0, (32, 32), (0, 0, 32, 32)).unwrap();
        assert_eq!(pixels.len(), 32 * 32 * 4);
        assert_eq!(&pixels[..4], &[255; 4]);
        let center = (16 * 32 + 16) * 4;
        assert_eq!(&pixels[center..center + 4], &[0, 0, 255, 255]);
        drop(doc);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn open_document_shares_the_path_and_reads_the_original_on_demand() {
        use std::fs;
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let dir = std::env::temp_dir().join(format!("leaf-pdf-share-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("测试文档.pdf");
        let replacement = dir.join("replacement.pdf");
        let length = fs::copy(sample, &path).unwrap();
        // Independent one-page PDF. Keep the offsets relative to its LF header.
        fs::write(&replacement, concat!(
            "%PDF-1.4\n",
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources <<>> >>\nendobj\n",
            "xref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n",
            "0000000058 00000 n \n0000000115 00000 n \n",
            "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n202\n%%EOF\n",
        )).unwrap();

        let engine = Engine::new().unwrap();
        SOURCE_BYTES.store(0, Ordering::Relaxed);
        let original = engine.open(&path, None).unwrap();
        assert_eq!(original.len(), 5);
        let opened = SOURCE_BYTES.load(Ordering::Relaxed);
        assert!(
            opened > 0 && opened < length,
            "read {opened} of {length} bytes on open"
        );
        drop(fs::OpenOptions::new().write(true).open(&path).unwrap());
        fs::rename(&replacement, &path).unwrap();
        let updated = engine.open(&path, None).unwrap();
        assert_eq!(updated.len(), 1);
        fs::remove_file(&path).unwrap();
        assert_eq!(updated.size(0).unwrap(), (200., 300.));
        let before_render = SOURCE_BYTES.load(Ordering::Relaxed);
        let image = original.render(4, (102, 132), (0, 0, 102, 132)).unwrap();
        assert!(image.iter().any(|&v| v < 128));
        assert!(SOURCE_BYTES.load(Ordering::Relaxed) > before_render);
        drop((original, updated));
        fs::remove_dir(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "Requires PDFium and the reading and restricted OCR samples"]
    fn idle_cache_release_preserves_pixels_and_search_and_rejects_unsafe_swaps() {
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples");
        let engine = Engine::new().unwrap();
        let mut doc = engine.open(&samples.join("reading.pdf"), None).unwrap();
        let raw = doc.raw.0;
        let hits = doc.search(0, "休息").unwrap();
        assert!(!hits.is_empty());
        let render =
            |doc: &Document<'_>| doc.render(4, (4896, 6336), (2200, 2400, 512, 512)).unwrap();
        let before = render(&doc);
        assert!(!doc.release_cache(|| true), "a tile still owns its page");
        doc.release_tile_page();
        assert!(
            !doc.release_cache(|| false),
            "file changed during the reload"
        );
        assert_eq!(doc.raw.0, raw);
        assert!(doc.release_cache(|| true));
        assert_ne!(doc.raw.0, raw);
        assert_eq!(doc.search(0, "休息").unwrap(), hits);
        assert!(render(&doc) == before);
        let mut restricted = engine
            .open(&samples.join("ocr-scan-restricted.pdf"), None)
            .unwrap();
        assert!(!restricted.release_cache(|| true));
    }

    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn adjacent_scan_tiles_share_one_page_until_expiry() {
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let engine = Engine::new().unwrap();
        let mut doc = engine.open(&path, None).unwrap();
        let full = (4896, 6336);
        let next = (2200, 2400, 512, 512);
        doc.render(4, full, (1688, 2400, 512, 512)).unwrap();
        let cached = doc.render(4, full, next).unwrap();
        assert_eq!(doc.loads.get(), 1);
        let deadline = doc.tile_page.get_mut().as_ref().unwrap().deadline;
        assert_eq!(doc.tile_timeout(deadline - TILE_GRACE), Some(TILE_GRACE));
        assert_eq!(doc.tile_timeout(deadline), None);
        assert!(doc.tile_page.get_mut().is_none());
        let fresh = doc.render(4, full, next).unwrap();
        assert_eq!(doc.loads.get(), 2);
        assert!(cached == fresh, "reuse must not change the decoded pixels");

        let zoom = (2448, 3168);
        let region = (0, 0, 512, 512);
        doc.render(4, zoom, region).unwrap();
        doc.render(3, zoom, region).unwrap();
        assert_eq!(doc.loads.get(), 4, "zoom and page changes invalidate reuse");
        assert!(
            doc.render_cancellable(3, zoom, region, 0, &AtomicBool::new(true), None)
                .is_err()
        );
        assert!(doc.tile_page.get_mut().is_none());
        doc.render(3, (102, 132), (0, 0, 102, 132)).unwrap();
        assert!(doc.tile_page.get_mut().is_none(), "no idle thumbnail page");
    }

    #[test]
    fn overscan_preserves_full_page_decode_level_at_the_edge() {
        let full = (4896, 6336);
        let region = (full.0 - 1024, full.1 - 1024, 1024, 1024);
        let (x, y, w, h) = Document::expand_scan(full, region, (2448, 3168));
        assert_eq!((x + w, y + h), full);
        assert!(w >= region.2 && h >= region.3);
        assert!(w > 2448 / 2 || h > 3168 / 2);
        assert!(w * h <= 1024 * 1024 + 2 * 1024 * 1024);
    }

    #[test]
    fn overscan_stays_bounded_and_avoids_unnecessary_expansion() {
        let region = (0, 0, 1536, 1024);
        for image in [(0, 0), (2448, 3168), (60_000, 80_000), (u32::MAX, u32::MAX)] {
            assert_eq!(
                Document::expand_scan((50_000, 70_000), region, image),
                region
            );
        }
        let max = (0, 0, 4096, 4096);
        assert_eq!(
            Document::expand_scan((20_000, 20_000), max, (10_000, 10_000)),
            max
        );
    }
}
