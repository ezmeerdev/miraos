//! Text through GDI: no font library to ship, and Windows handles font
//! fallback and complex scripts (Urdu, Arabic, CJK) for us.

use super::surface::Surface;
use crate::ui::{Align, Text, TextStyle};
use std::collections::HashMap;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::core::w;

#[derive(Default)]
pub struct GdiText {
    scratch: Option<Surface>,
    fonts: HashMap<(i32, bool), HFONT>,
}

impl GdiText {
    fn font(&mut self, height: i32, bold: bool) -> HFONT {
        *self.fonts.entry((height, bold)).or_insert_with(|| {
            // SAFETY: constant arguments and a static face name.
            unsafe {
                CreateFontW(
                    -height,
                    0,
                    0,
                    0,
                    if bold { 600 } else { 400 },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    w!("Segoe UI"),
                )
            }
        })
    }

    /// Called when the DPI changes, which invalidates every cached size.
    pub fn reset(&mut self) {
        for (_, font) in self.fonts.drain() {
            // SAFETY: the font is not selected into any DC between draws.
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
        self.scratch = None;
    }
}

impl Text for GdiText {
    fn draw(&mut self, target: &mut Pixmap, s: &str, x: f32, y: f32, width: f32, style: TextStyle) {
        let w = width.ceil() as i32;
        let h = (style.size * 1.8).ceil() as i32;
        if w <= 0 || h <= 0 || s.is_empty() || style.color[3] == 0 {
            return;
        }
        let font = self.font(style.size.round() as i32, style.bold);
        if self
            .scratch
            .as_ref()
            .is_none_or(|b| b.width < w || b.height < h)
        {
            let (ow, oh) = self
                .scratch
                .as_ref()
                .map_or((0, 0), |b| (b.width, b.height));
            self.scratch = Surface::new(w.max(ow), h.max(oh)).ok();
        }
        let Some(buf) = self.scratch.as_mut() else {
            return;
        };
        let stride = buf.width as usize;
        buf.pixels().fill(0);

        let mut utf16: Vec<u16> = s.encode_utf16().collect();
        let align = match style.align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // SAFETY: the DC and font are alive; DT_MODIFYSTRING is not set, so
        // the string is not written to.
        unsafe {
            let old = SelectObject(buf.dc, font.into());
            SetBkMode(buf.dc, TRANSPARENT);
            SetTextColor(buf.dc, COLORREF(0x00ff_ffff));
            DrawTextW(
                buf.dc,
                &mut utf16,
                &mut rect,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            let _ = GdiFlush();
            SelectObject(buf.dc, old);
        }

        // White-on-black output is a coverage mask; tint it and blend it in.
        let (tw, th) = (target.width() as i32, target.height() as i32);
        let (left, top) = (x.round() as i32, (y - h as f32 / 2.0).round() as i32);
        let [r, g, b, a] = style.color.map(u32::from);
        let src = buf.pixels();
        let data = target.data_mut();
        for row in 0..h.min(th - top) {
            if top + row < 0 {
                continue;
            }
            for col in 0..w.min(tw - left) {
                if left + col < 0 {
                    continue;
                }
                let cover = ((src[row as usize * stride + col as usize] >> 8) & 0xff) * a / 255;
                if cover == 0 {
                    continue;
                }
                let i = ((top + row) * tw + left + col) as usize * 4;
                for (c, v) in [r, g, b, 255].into_iter().enumerate() {
                    data[i + c] =
                        ((v * cover + u32::from(data[i + c]) * (255 - cover)) / 255) as u8;
                }
            }
        }
    }
}
