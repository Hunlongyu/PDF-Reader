use super::*;
use crate::protocol::{ImageHit, MAX_IMAGE_PIXELS};
use windows::Win32::{
    Foundation::{GlobalFree, HANDLE},
    Graphics::Gdi::BITMAPINFOHEADER,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::Input::KeyboardAndMouse::GetActiveWindow,
};

#[derive(Default)]
pub(super) struct ImageCopy {
    token: u64,
    epoch: u64,
    target: Option<Target>,
    copying: bool,
}

struct Target {
    page: usize,
    at: Point,
    anchor: Point,
    offered: bool,
}

impl ImageCopy {
    pub(super) fn dismiss(&mut self) {
        self.target = None;
    }
}

impl Reader {
    pub(super) fn probe_image(&mut self, page: usize, at: Point, anchor: Point) {
        let token = self.image_copy.token.wrapping_add(1);
        self.image_copy = ImageCopy {
            epoch: self.epoch,
            token,
            copying: false,
            target: Some(Target {
                page,
                at,
                anchor,
                offered: false,
            }),
        };
        self.send(Request::ImageAt {
            token,
            page,
            at,
            copy: false,
        });
    }

    pub(super) fn copy_image(&mut self) {
        let state = &mut self.image_copy;
        if state.epoch != self.epoch {
            return;
        }
        let Some(target) = state.target.take().filter(|t| t.offered) else {
            return;
        };
        let token = state.token.wrapping_add(1);
        state.token = token;
        state.copying = true;
        self.send(Request::ImageAt {
            token,
            page: target.page,
            at: target.at,
            copy: true,
        });
    }

    pub(super) fn image_reply(&mut self, token: u64, result: Result<ImageHit, PdfError>) {
        let state = &mut self.image_copy;
        if state.epoch != self.epoch || state.token != token {
            return;
        }
        // A probe may open the menu, but only a second request explicitly
        // initiated by the menu item can write to the Windows clipboard.
        if !std::mem::take(&mut state.copying) {
            if let Some(target) = &mut state.target
                && !target.offered
                && matches!(result, Ok(ImageHit::Present))
            {
                target.offered = true;
                self.cx.emit("imageMenu", json!(target.anchor));
            }
            return;
        }
        let error = match result {
            Ok(ImageHit::Bitmap {
                width,
                height,
                pixels,
            }) => {
                if write_bitmap(width, height, &pixels) {
                    return;
                }
                "tabs.copy_failed"
            }
            Err(ref error) => error.key(),
            _ => "pdf.extract_image",
        };
        self.cx.emit("imageError", json!(error));
    }
}

fn header(width: u32, height: u32, len: usize) -> Option<BITMAPINFOHEADER> {
    let count = width.checked_mul(height)?;
    if count == 0 || count > MAX_IMAGE_PIXELS || len != count as usize * 4 {
        return None;
    }
    Some(BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32,
        biPlanes: 1,
        biBitCount: 32,
        biSizeImage: len as u32,
        ..Default::default()
    })
}

// Use CF_DIB so Paint and older Win32 paste targets can read the image
// directly without a PNG/base64 round trip on the foreground thread.
fn write_bitmap(width: u32, height: u32, pixels: &[u8]) -> bool {
    const CF_DIB: u32 = 8;
    let Some(info) = header(width, height, pixels.len()) else {
        return false;
    };
    unsafe {
        let owner = GetActiveWindow();
        if owner.is_invalid() {
            return false;
        }
        let len = size_of::<BITMAPINFOHEADER>() + pixels.len();
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, len) else {
            return false;
        };
        let ptr = GlobalLock(memory).cast::<BITMAPINFOHEADER>();
        if !ptr.is_null() {
            ptr.write(info);
            ptr.add(1)
                .cast::<u8>()
                .copy_from_nonoverlapping(pixels.as_ptr(), pixels.len());
            let _ = GlobalUnlock(memory);
            if OpenClipboard(Some(owner)).is_ok() {
                let written = EmptyClipboard().is_ok()
                    && SetClipboardData(CF_DIB, Some(HANDLE(memory.0))).is_ok();
                let _ = CloseClipboard();
                if written {
                    // Windows now owns the allocation.
                    return true;
                }
            }
        }
        let _ = GlobalFree(Some(memory));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_header_requires_a_complete_bounded_image() {
        let info = header(3, 2, 24).unwrap();
        assert_eq!((info.biWidth, info.biHeight, info.biSizeImage), (3, 2, 24));
        assert_eq!((info.biBitCount, info.biPlanes, info.biSize), (32, 1, 40));
        assert!(header(3, 2, 23).is_none());
        assert!(header(0, 1, 0).is_none());
        assert!(header(u32::MAX, 2, 0).is_none());
        assert!(header(MAX_IMAGE_PIXELS, 2, MAX_IMAGE_PIXELS as usize * 8).is_none());
    }
}
