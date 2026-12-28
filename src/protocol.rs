use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

pub type Point = (f32, f32);
pub type Rect = (f32, f32, f32, f32);
pub const MAX_PAGES: usize = 200_000;
#[cfg(feature = "pro")]
pub const MAX_PASSAGE_RECTS: usize = 96;
#[cfg(feature = "pro")]
pub const MAX_PASSAGE_CHARS: usize = 1_500;
#[cfg(feature = "pro")]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Passage {
    pub page: usize,
    pub text: String,
    pub rects: Vec<Rect>,
}
#[cfg(feature = "pro")]
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum TranslationSource {
    Text(String),
    Passages(Vec<Passage>),
}
// Local lookups for the two panes have their own single slot. They cannot
// supersede clipboard requests or change the Find query and its result list.
#[cfg(feature = "pro")]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ParallelTarget {
    Selection { start: usize, end: usize },
    Phrase(String),
}
#[cfg(feature = "pro")]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ParallelResult {
    Text(String),
    Hits(PageMatches),
}
pub type Outline = Vec<(Option<usize>, String, usize)>;

// Avoid filesystem I/O while matching restored tabs. A Mac volume may
// be case-sensitive, so never substitute a differently cased document.
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_word: bool,
    #[cfg(feature = "pro")]
    #[serde(default)]
    pub ocr: bool,
    #[cfg(feature = "pro")]
    #[serde(default)]
    pub tier: crate::ocr::Tier,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct PageMatches {
    #[serde(skip)]
    pub has_text: bool,
    pub rects: Vec<Rect>,
    // Character start and exclusive rectangle end. A match may span lines.
    pub groups: Vec<(i32, usize)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PreviewRequest {
    pub token: u64,
    pub page: usize,
    pub first: usize,
    pub starts: Vec<i32>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Preview {
    pub text: String,
    /// Start of this specific occurrence in the normalized UTF-16 excerpt.
    pub offset: u32,
}

/// Only viewport coordinates and a zoom mode can cross a restart.
#[derive(Clone, Copy, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Position {
    pub place: crate::layout::Place,
    pub scale: crate::layout::Scale,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Startup {
    #[cfg(feature = "pro")]
    #[serde(default)]
    pub ocr_cache: bool,
    #[cfg(feature = "pro")]
    #[serde(default)]
    pub ocr_tier: crate::ocr::Tier,
    pub zoom: String,
    pub tabs: Vec<Option<(PathBuf, Option<Position>)>>,
    pub active: usize,
    pub files: Vec<(PathBuf, Option<Position>)>,
}

/// The PDF worker has no UI locale. Keep the failure intact so a change
/// of language can also update messages already visible in the viewport.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PdfError {
    key: std::borrow::Cow<'static, str>,
    detail: Option<Box<str>>,
}

impl PdfError {
    pub const PASSWORD: &'static str = "pdf.password";
    pub const INVALID_PASSWORD: &'static str = "pdf.password_invalid";

    pub const fn new(key: &'static str) -> Self {
        Self {
            key: std::borrow::Cow::Borrowed(key),
            detail: None,
        }
    }

    pub fn with_detail(key: &'static str, detail: impl Into<Box<str>>) -> Self {
        Self {
            key: key.into(),
            detail: Some(detail.into()),
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn detail(&self) -> &str {
        self.detail.as_deref().unwrap_or_default()
    }

    pub fn is_password(&self) -> bool {
        matches!(self.key(), Self::PASSWORD | Self::INVALID_PASSWORD)
    }
}

impl From<&'static str> for PdfError {
    fn from(key: &'static str) -> Self {
        Self::new(key)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct PageLink {
    pub bounds: Rect,
    /// Internal links are resolved by PDFium at the exact click point.
    pub url: Option<crate::web_url::WebUrl>,
}

/// The preview and the reader must agree on where each tab ends up.
pub fn moved_tab_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

/// Full tab paths are sent only on tab changes, never for normal scrolling.
#[derive(serde::Serialize, serde::Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<[u8; 32]>,
    pub identifying: bool,
    /// Outer None leaves the strip unchanged. An inner None is the Home tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tabs: Option<Vec<Option<PathBuf>>>,
    pub active: usize,
    /// Present only for an opened, stable revision of the active PDF.
    #[cfg(feature = "pro")]
    pub revision: Option<[u8; 32]>,
    pub page: usize,
    pub count: usize,
    pub zoom: u32,
    pub next_fit_page: bool,
    pub sidebar: bool,
    pub rail_width: u32,
    pub panel_width: u32,
    pub outline_open: bool,
    pub outline_folding: Option<bool>,
    pub results_open: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub search: String,
    pub has_matches: bool,
}

/// Page indices are zero-based. Rectangles use logical pixels relative to
/// the paper viewport, with neither sidebar nor scrollbar included in view.
#[cfg(feature = "pro")]
#[derive(Default, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct ParallelFrames {
    pub page: usize,
    pub rotation: u8,
    pub view: Point,
    pub pages: Vec<(usize, Rect)>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tile {
    pub page: usize,
    /// Additional clockwise quarter-turns for this tab only.
    pub rotation: u8,
    pub full: (u32, u32),
    pub region: (u32, u32, u32, u32),
    pub thumb: bool,
}

impl Tile {
    // Both ends of the pipe derive this geometry independently. A preview
    // is always a complete low-resolution page, never a native render hit.
    pub fn tab_preview(page: usize, (w, h): Point, rotation: u8) -> Option<Self> {
        if rotation > 3 || ![w, h].into_iter().all(|n| n.is_finite() && n > 0.) {
            return None;
        }
        let (w, h) = if rotation % 2 == 1 { (h, w) } else { (w, h) };
        let pixels = |side: f32| (side / w.max(h) * 600.).round().max(1.) as u32;
        let full = (pixels(w), pixels(h));
        Some(Self {
            page,
            rotation,
            full,
            region: (0, 0, full.0, full.1),
            thumb: true,
        })
    }
}

/// Read only on demand. Keep document metadata out of frequent State updates.
#[derive(Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct DocumentProperties {
    pub bytes: u64,
    pub title: String,
    pub author: String,
    pub created: String,
    pub modified: String,
    pub version: Option<i32>,
    pub page: usize,
    pub count: usize,
    pub size: Option<Point>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SelectionAction {
    Copy,
    SmartCopy,
    Search,
    Find(u64),
}

impl SelectionAction {
    /// Normalize only the final selection, after permission and size checks.
    pub fn prepare(self, text: String) -> String {
        match self {
            Self::SmartCopy => crate::smart_copy::clean(&text),
            _ => text,
        }
    }
}

// Keep an extracted bitmap inside one bounded IPC payload. Both the decoder
// and the clipboard owner check the dimensions before allocating memory.
pub const MAX_IMAGE_PIXELS: u32 = 12 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
pub enum ImageHit {
    None,
    Present,
    Bitmap {
        width: u32,
        height: u32,
        // 32-bit bottom-up BGRA, ready for a Windows DIB.
        pixels: Vec<u8>,
    },
}

/// The action travels with the exact range that was requested, even when
/// the user invokes another action before the worker replies.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ReadRange {
    pub token: u64,
    pub action: SelectionAction,
    pub page: usize,
    /// Inclusive PDFium character indices, not UTF-16 string offsets.
    pub start: usize,
    pub last_page: usize,
    pub end: usize,
}

/// A snapshot of the range the user chose. Indices are inclusive and zero-based.
#[cfg(feature = "pro")]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ProTextRange {
    pub id: u64,
    pub page: usize,
    pub start: usize,
    pub last_page: usize,
    /// None only for the explicit whole-page action.
    pub end: Option<usize>,
    pub ocr: OcrMode,
    pub tier: crate::ocr::Tier,
}

#[cfg(feature = "pro")]
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum OcrMode {
    Off,
    IfNeeded,
    Image,
    /// Normalized coordinates on one unrotated page. Never a whole-page fallback.
    Region(Rect),
}

#[cfg(feature = "pro")]
pub const MAX_PRO_TEXT_CHARS: usize = 12_000;

/// The complete pages between the two endpoints need line highlights only.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Part {
    Full,
    Edge {
        at: Point,
        first: bool,
        anchor: bool,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Request {
    Ping,
    Print {
        job: crate::printing::Job,
        revision: Option<[u8; 32]>,
    },
    CancelPrint,
    #[cfg(windows)]
    ReleaseIdleHeap,
    Identify,
    #[cfg(feature = "pro")]
    OcrSettings {
        tier: crate::ocr::Tier,
        cache: bool,
    },
    #[cfg(feature = "pro")]
    Retrieve {
        id: u64,
        question: String,
        tier: Option<crate::ocr::Tier>,
        pages: Vec<usize>,
    },
    #[cfg(feature = "pro")]
    CancelRetrieve(u64),
    /// Pull a single zero-based page. Only the shell chooses when to advance
    /// to the next page, including after a pause or a failed translation.
    #[cfg(feature = "pro")]
    TranslationPage {
        id: u64,
        page: usize,
        tier: Option<crate::ocr::Tier>,
        passages: bool,
    },
    #[cfg(feature = "pro")]
    CancelTranslationPage(u64),
    #[cfg(feature = "pro")]
    ParallelLookup {
        ticket: u64,
        page: usize,
        target: Option<ParallelTarget>,
    },
    Open {
        epoch: u64,
        path: PathBuf,
        password: Option<String>,
        page: usize,
        recent: bool,
    },
    /// Try the target without retiring the currently displayed document.
    PrepareTab {
        ticket: u64,
        path: PathBuf,
        page: usize,
        preview_rotation: Option<u8>,
        restore_tool: bool,
    },
    CommitTab {
        ticket: u64,
        epoch: u64,
    },
    DiscardTab {
        ticket: u64,
    },
    Close,
    /// Validate a stable change at the current reading position.
    Refresh {
        page: usize,
        password: Option<String>,
    },
    /// All commands queued before this belong to the previous PDF.
    Resume {
        epoch: u64,
    },
    Properties {
        token: u64,
        page: usize,
    },
    Render {
        tile: Tile,
        #[serde(skip)]
        cancel: Arc<AtomicBool>,
        read_links: bool,
    },
    Find {
        query: String,
        options: FindOptions,
        token: u64,
        start: usize,
    },
    Previews(PreviewRequest),
    SelectionBoxes {
        page: usize,
    },
    ReadRange(ReadRange),
    #[cfg(feature = "pro")]
    ProText(ProTextRange),
    Word {
        token: u64,
        page: usize,
        at: Point,
        paragraph: bool,
    },
    EndBoxes(usize),
    CancelSelection,
    Part {
        token: u64,
        page: usize,
        part: Part,
    },
    Select {
        token: u64,
        page: usize,
        from: Point,
        to: Point,
    },
    Link {
        page: usize,
        at: Point,
    },
    TextLinks(usize),
    ImageAt {
        token: u64,
        page: usize,
        at: Point,
        copy: bool,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Reply {
    pub epoch: u64,
    pub event: Event,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Event {
    Pong,
    PrintStatus {
        phase: String,
        done: usize,
        total: usize,
    },
    Fingerprint(Option<[u8; 32]>),
    #[cfg(feature = "pro")]
    IndexProgress {
        id: u64,
        processed: usize,
        total: usize,
    },
    #[cfg(feature = "pro")]
    Retrieved {
        id: u64,
        result: Result<Vec<Passage>, PdfError>,
        skipped: usize,
    },
    RendererLost,
    /// Still belongs to the outgoing epoch. A missing revision requires Open.
    TabPrepared {
        ticket: u64,
        count: usize,
        page: usize,
        size: Point,
        revision: Option<[u8; 32]>,
        /// Already verified for small PDFs. Otherwise send Identify on commit.
        fingerprint: Option<[u8; 32]>,
        /// Only requested when no usable frame is available in the viewport.
        preview: Option<(Tile, Vec<u8>)>,
    },
    NoText(u64),
    SourceChanged,
    Refreshed {
        count: usize,
        size: Point,
        revision: Option<[u8; 32]>,
    },
    Ready {
        count: usize,
        page: usize,
        size: Point,
        /// Original path for an explicit open, independent of the active tab.
        recent: Option<PathBuf>,
        revision: Option<[u8; 32]>,
    },
    Failed(PdfError),
    Properties {
        token: u64,
        data: Box<DocumentProperties>,
    },
    Sizes(Vec<(usize, Point)>),
    Outline(Outline),
    Image {
        tile: Tile,
        #[serde(skip)]
        cancel: Arc<AtomicBool>,
        pixels: Result<Vec<u8>, PdfError>,
        links: Option<Vec<PageLink>>,
    },
    TextLinks {
        page: usize,
        links: Vec<PageLink>,
    },
    ImageAt {
        token: u64,
        result: Result<ImageHit, PdfError>,
    },
    Found {
        token: u64,
        /// Whole pages in search order, including a possible wrap to page zero.
        pages: Vec<(usize, PageMatches)>,
    },
    Previews {
        token: u64,
        first: usize,
        lines: Vec<Preview>,
    },
    SearchDone(u64),
    #[cfg(feature = "pro")]
    OcrProgress {
        token: u64,
        processed: usize,
        total: usize,
    },
    #[cfg(feature = "pro")]
    OcrError {
        token: u64,
        error: PdfError,
    },
    #[cfg(feature = "pro")]
    OcrLayerChanged(Option<usize>),
    SelectionBoxes {
        page: usize,
        #[cfg(feature = "pro")]
        ocr: bool,
        /// None asks the viewport to fall back to worker-side selection.
        result: Result<Option<Vec<Rect>>, PdfError>,
    },
    RangeText {
        token: u64,
        action: SelectionAction,
        result: Result<String, PdfError>,
    },
    #[cfg(feature = "pro")]
    ProText {
        id: u64,
        page: usize,
        result: Result<String, PdfError>,
    },
    /// The complete local source and whether a possible scan was skipped.
    /// The per-service input limit applies later, to each translated chunk.
    #[cfg(feature = "pro")]
    TranslationPage {
        id: u64,
        page: usize,
        result: Result<(TranslationSource, bool), PdfError>,
    },
    #[cfg(feature = "pro")]
    ParallelLookup {
        ticket: u64,
        page: usize,
        result: ParallelResult,
    },
    Word {
        token: u64,
        page: usize,
        result: Result<(String, Vec<Rect>), PdfError>,
    },
    EndBoxes {
        page: usize,
        #[cfg(feature = "pro")]
        ocr: bool,
        result: Result<Option<Vec<Rect>>, PdfError>,
    },
    Part {
        token: u64,
        page: usize,
        part: Part,
        result: Result<(usize, Vec<Rect>), PdfError>,
    },
    Selection {
        token: u64,
        page: usize,
        result: Result<(String, Vec<Rect>), PdfError>,
    },
    Jump(usize),
}

#[cfg(test)]
mod tests {
    use super::{PdfError, Tile};

    #[test]
    fn tab_preview_respects_orientation_and_clamps_the_short_side() {
        for (rotation, expected) in [
            (0, (400, 600)),
            (1, (600, 400)),
            (2, (400, 600)),
            (3, (600, 400)),
        ] {
            let tile = Tile::tab_preview(5, (200., 300.), rotation).unwrap();
            assert!(tile.thumb);
            assert_eq!(tile.page, 5);
            assert_eq!(tile.rotation, rotation);
            assert_eq!(tile.full, expected);
            assert_eq!(tile.region, (0, 0, expected.0, expected.1));
        }
        assert_eq!(
            Tile::tab_preview(0, (0.1, 12000.), 3).unwrap().full,
            (600, 1)
        );
        assert!(Tile::tab_preview(0, (10., 20.), 4).is_none());
        assert!(Tile::tab_preview(0, (0., 20.), 0).is_none());
        assert!(Tile::tab_preview(0, (10., f32::INFINITY), 0).is_none());
    }

    #[test]
    fn only_pro_publishes_the_open_document_revision() {
        let state = super::State {
            count: 1,
            page: 1,
            #[cfg(feature = "pro")]
            revision: Some([0xAB; 32]),
            ..Default::default()
        };
        let value = serde_json::to_value(&state).unwrap();
        assert_eq!(value.get("revision").is_some(), cfg!(feature = "pro"));
        assert!(serde_json::from_value::<super::State>(value).unwrap() == state);
    }

    #[test]
    fn only_password_failures_request_an_unlock_dialog() {
        let password = PdfError::new(PdfError::PASSWORD);
        assert!(password.is_password());
        assert!(password.detail().is_empty());
        assert!(PdfError::new(PdfError::INVALID_PASSWORD).is_password());
        let missing = PdfError::with_detail("pdf.missing_symbol", "FPDF_Password");
        assert!(!missing.is_password());
        assert_eq!(missing.key(), "pdf.missing_symbol");
        assert_eq!(missing.detail(), "FPDF_Password");
        assert!(!PdfError::new("pdf.encryption").is_password());
    }
}
