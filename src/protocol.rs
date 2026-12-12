use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

pub type Point = (f32, f32);
pub type Rect = (f32, f32, f32, f32);
pub type Outline = Vec<(usize, String, usize)>;

/// The PDF worker has no UI locale. Keep the failure intact so a change
/// of language can also update messages already visible in the viewport.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PdfError {
    key: &'static str,
    detail: Option<Box<str>>,
}

impl PdfError {
    pub const PASSWORD: &'static str = "pdf.password";
    pub const INVALID_PASSWORD: &'static str = "pdf.password_invalid";

    pub const fn new(key: &'static str) -> Self {
        Self { key, detail: None }
    }

    pub fn with_detail(key: &'static str, detail: impl Into<Box<str>>) -> Self {
        Self {
            key,
            detail: Some(detail.into()),
        }
    }

    pub fn key(&self) -> &'static str {
        self.key
    }

    pub fn detail(&self) -> &str {
        self.detail.as_deref().unwrap_or_default()
    }

    pub fn is_password(&self) -> bool {
        matches!(self.key, Self::PASSWORD | Self::INVALID_PASSWORD)
    }
}

impl From<&'static str> for PdfError {
    fn from(key: &'static str) -> Self {
        Self::new(key)
    }
}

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
    /// Outer None leaves the strip unchanged. An inner None is the Home tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tabs: Option<Vec<Option<PathBuf>>>,
    pub active: usize,
    pub page: usize,
    pub count: usize,
    pub zoom: u32,
    pub next_fit_page: bool,
    pub sidebar: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub search: String,
    pub has_matches: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Tile {
    pub page: usize,
    pub full: (u32, u32),
    pub region: (u32, u32, u32, u32),
    pub thumb: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionAction {
    Copy,
    Search,
}

/// The action travels with the exact range that was requested, even when
/// the user invokes another action before the worker replies.
pub struct ReadRange {
    pub token: u64,
    pub action: SelectionAction,
    pub page: usize,
    /// Inclusive PDFium character indices, not UTF-16 string offsets.
    pub start: usize,
    pub end: usize,
}

pub enum Request {
    Open {
        epoch: u64,
        path: PathBuf,
        password: Option<String>,
        page: usize,
        recent: bool,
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
    Render {
        tile: Tile,
        cancel: Arc<AtomicBool>,
        read_links: bool,
    },
    Find {
        query: String,
        token: u64,
        start: usize,
    },
    SelectionBoxes {
        page: usize,
    },
    ReadRange(ReadRange),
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
}

pub struct Reply {
    pub epoch: u64,
    pub event: Event,
}

pub enum Event {
    SourceChanged,
    Refreshed {
        count: usize,
        size: Point,
    },
    Ready {
        count: usize,
        page: usize,
        size: Point,
        /// Original path for an explicit open, independent of the active tab.
        recent: Option<PathBuf>,
    },
    Failed(PdfError),
    Sizes(Vec<(usize, Point)>),
    Outline(Outline),
    Image {
        tile: Tile,
        cancel: Arc<AtomicBool>,
        pixels: Result<Vec<u8>, PdfError>,
        links: Option<Vec<PageLink>>,
    },
    TextLinks {
        page: usize,
        links: Vec<PageLink>,
    },
    Found {
        token: u64,
        page: usize,
        rects: Vec<Rect>,
    },
    SearchDone(u64),
    SelectionBoxes {
        page: usize,
        /// None asks the viewport to fall back to worker-side selection.
        result: Result<Option<Vec<Rect>>, PdfError>,
    },
    RangeText {
        token: u64,
        action: SelectionAction,
        result: Result<String, PdfError>,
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
    use super::PdfError;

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
