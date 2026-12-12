use super::*;
use crate::web_url::WebUrl;
use nsh_core::open_url::MAX_URL_LEN;

// Bound metadata retained per page even if it has thousands of long URIs.
pub(super) const URL_BUDGET: usize = 256 * 1024;

impl Document<'_> {
    pub(super) fn annotation_url(&self, link: Handle, remaining: &mut usize) -> Option<WebUrl> {
        const URI: u32 = 3;
        let api = self.api;
        let action = unsafe { (api.FPDFLink_GetAction)(link) };
        if action.is_null() || unsafe { (api.FPDFAction_GetType)(action) } != URI {
            return None;
        }
        // URI actions return bytes including the trailing NUL, unlike the
        // UTF-16 values provided by PDFium's plain-text link detector.
        let read = api.FPDFAction_GetURIPath;
        let n = unsafe { read(self.raw.0, action, null_mut(), 0) };
        if !(2..=MAX_URL_LEN.min(*remaining) + 1).contains(&(n as usize)) {
            return None;
        }
        let mut buf = vec![0u8; n as usize];
        if unsafe { read(self.raw.0, action, buf.as_mut_ptr().cast(), n) } != n {
            return None;
        }
        let url = WebUrl::parse(std::str::from_utf8(buf.strip_suffix(&[0])?).ok()?)?;
        *remaining = remaining.checked_sub(url.as_str().len())?;
        Some(url)
    }

    fn detected_url(&self, links: Handle, i: i32) -> Option<(WebUrl, i32, i32)> {
        let read = self.api.FPDFLink_GetURL;
        let n = unsafe { read(links, i, null_mut(), 0) };
        if !(2..=MAX_URL_LEN as i32 + 1).contains(&n) {
            return None;
        }
        let mut buf = vec![0u16; n as usize];
        if unsafe { read(links, i, buf.as_mut_ptr(), n) } != n {
            return None;
        }
        let raw = String::from_utf16(buf.strip_suffix(&[0])?).ok()?;
        let (mut start, mut count) = (0, 0);
        if unsafe { (self.api.FPDFLink_GetTextRange)(links, i, &mut start, &mut count) } == 0 {
            return None;
        }
        // PDFium sometimes includes the following Chinese sentence. Shorten
        // both the destination and its hit area. It can also prepend http://
        // to a visible www. address, so use the source count, not URL length.
        let url = raw
            .split([
                '，', '。', '；', '！', '？', '、', '）', '】', '》', '”', '」',
            ])
            .next()?;
        count -= raw[url.len()..].chars().count() as i32;
        Some((WebUrl::parse(url)?, start, count))
    }

    pub(crate) fn text_links(&self, index: usize) -> Vec<PageLink> {
        let Ok(page) = self.page(index) else {
            return vec![];
        };
        let Ok(text) = self.text(&page) else {
            return vec![];
        };
        let api = self.api;
        let raw = unsafe { (api.FPDFLink_LoadWebLinks)(text.0) };
        let Ok(links) = Owned::new(raw, api.FPDFLink_CloseWebLinks, "pdf.detect_urls") else {
            return vec![];
        };
        let n = unsafe { (api.FPDFLink_CountWebLinks)(links.0) };
        let mut result = Vec::new();
        let mut rects = Vec::new();
        let mut remaining = URL_BUDGET;
        for i in 0..n.min(MAX_PAGE_LINKS as i32) {
            let Some((url, start, count)) = self.detected_url(links.0, i) else {
                continue;
            };
            rects.clear();
            self.rects(page.0, text.0, start, count, &mut rects);
            if rects.len() + result.len() > MAX_PAGE_LINKS || url.as_str().len() > remaining {
                break;
            }
            // Explicit annotations own their text, including unsupported
            // actions. Never substitute a different URL printed underneath.
            if rects.iter().any(|&(x, y, w, h)| {
                self.page_point(page.0, (x + w / 2., y + h / 2.))
                    .is_none_or(|(px, py)| {
                        !unsafe { (api.FPDFLink_GetLinkAtPoint)(page.0, px, py) }.is_null()
                    })
            }) {
                continue;
            }
            remaining -= url.as_str().len();
            result.extend(rects.iter().map(|&bounds| PageLink {
                bounds,
                url: Some(url.clone()),
            }));
        }
        result
    }
}
