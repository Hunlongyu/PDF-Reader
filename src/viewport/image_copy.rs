use super::*;
use crate::protocol::{ImageHit, MAX_IMAGE_PIXELS};
#[cfg(windows)]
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
        // initiated by the menu item can write to the system clipboard.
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
                if write_bitmap(width, height, pixels) {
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

fn valid_bitmap(width: u32, height: u32, len: usize) -> Option<()> {
    let count = width.checked_mul(height)?;
    if count == 0 || count > MAX_IMAGE_PIXELS || len != count as usize * 4 {
        return None;
    }
    Some(())
}

#[cfg(target_os = "linux")]
fn flip_rows(data: &mut [u8], stride: usize) {
    // Swap whole rows in place. The clipboard can then own the renderer buffer
    // without a second allocation of up to 48 MiB.
    let (top, bottom) = data.split_at_mut((data.len() / stride / 2) * stride);
    for (a, b) in top
        .chunks_exact_mut(stride)
        .zip(bottom.rchunks_exact_mut(stride))
    {
        a.swap_with_slice(b);
    }
}

#[cfg(target_os = "linux")]
fn write_bitmap(width: u32, height: u32, mut pixels: Vec<u8>) -> bool {
    use nsh_platform_linux::gtk4::{gdk, glib, prelude::*};
    if valid_bitmap(width, height, pixels.len()).is_none() {
        return false;
    }
    let Some(display) = gdk::Display::default() else {
        return false;
    };
    let stride = width as usize * 4;
    flip_rows(&mut pixels, stride);
    let texture = gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk::MemoryFormat::B8g8r8a8,
        &glib::Bytes::from_owned(pixels),
        stride,
    );
    display.clipboard().set_texture(&texture);
    true
}

#[cfg(target_os = "macos")]
fn write_bitmap(width: u32, height: u32, pixels: Vec<u8>) -> bool {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    use nsh_platform_macos::{
        objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG},
        objc2_foundation::NSData,
    };
    if valid_bitmap(width, height, pixels.len()).is_none() {
        return false;
    }
    // The renderer sends a bottom-up BGRA DIB on all platforms.
    let mut rgba = Vec::with_capacity(pixels.len());
    for row in pixels.chunks_exact(width as usize * 4).rev() {
        for &[b, g, r, a] in row.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let mut png = Vec::new();
    if PngEncoder::new(&mut png)
        .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
        .is_err()
    {
        return false;
    }
    let data = NSData::from_vec(png);
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // AppKit exports a process-lifetime NSString constant.
    pasteboard.setData_forType(Some(&data), unsafe { NSPasteboardTypePNG })
}

#[cfg(windows)]
fn header(width: u32, height: u32, len: usize) -> Option<BITMAPINFOHEADER> {
    valid_bitmap(width, height, len)?;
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
#[cfg(windows)]
fn write_bitmap(width: u32, height: u32, pixels: Vec<u8>) -> bool {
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

    #[cfg(target_os = "linux")]
    #[test]
    fn clipboard_converts_bottom_up_images_without_mirroring_pixels() {
        let mut rows = [1, 2, 3, 4, 5, 6];
        flip_rows(&mut rows, 2);
        assert_eq!(rows, [5, 6, 3, 4, 1, 2]);
        flip_rows(&mut rows[..4], 2);
        assert_eq!(rows, [3, 4, 5, 6, 1, 2]);
    }

    #[cfg(windows)]
    #[test]
    fn clipboard_header_requires_a_complete_bounded_image() {
        let info = header(3, 2, 24).unwrap();
        assert_eq!((info.biWidth, info.biHeight, info.biSizeImage), (3, 2, 24));
        assert_eq!((info.biBitCount, info.biPlanes, info.biSize), (32, 1, 40));
    }

    #[test]
    fn clipboard_checks_dimensions_before_allocating() {
        assert!(valid_bitmap(3, 2, 24).is_some());
        assert!(valid_bitmap(3, 2, 23).is_none());
        assert!(valid_bitmap(0, 1, 0).is_none());
        assert!(valid_bitmap(u32::MAX, 2, 0).is_none());
        assert!(valid_bitmap(MAX_IMAGE_PIXELS, 2, MAX_IMAGE_PIXELS as usize * 8).is_none());
    }
}
