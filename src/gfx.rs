//! Drawing with Direct2D's software rasteriser into a 32-bit bitmap.
//!
//! The bitmap keeps its alpha channel, so Mica shows through wherever nothing is
//! painted. No GPU device is created, which saves tens of megabytes of memory.

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
    },
    core::{Interface, PCWSTR, Result, w},
};

#[derive(Clone, Copy, Default, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}
impl Rect {
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        rect(self.x + dx, self.y + dy, self.w - 2.0 * dx, self.h - 2.0 * dy)
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy)]
pub enum Font {
    Input,
    Title,
    Answer,
    Body,
    Strong,
    Caption,
    CaptionStrong,
    Icon,
    IconLarge,
    IconSmall,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Gfx {
    write: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: Vec<IDWriteTextFormat>,
    dc: HDC,
    stock: HGDIOBJ,
    dib: HBITMAP,
    bits: *mut u8,
    size: (i32, i32),
}

fn color(argb: u32) -> D2D1_COLOR_F {
    let c = |s: u32| (argb >> s & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a: c(24) }
}

const PIXELS: D2D1_PIXEL_FORMAT =
    D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let rt = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: PIXELS,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            // ClearType needs an opaque background, so use greyscale like WinUI does.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&color(0), None)?;
            let (text, display, icons) =
                (w!("Segoe UI Variable Text"), w!("Segoe UI Variable Display"), w!("Segoe Fluent Icons"));
            let (normal, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            // Same order as `Font`.
            let fonts = [
                (display, normal, 20.0),
                (display, semi, 20.0),
                (display, semi, 28.0),
                (text, normal, 14.0),
                (text, semi, 14.0),
                (text, normal, 12.0),
                (text, semi, 12.0),
                (icons, normal, 16.0),
                (icons, normal, 20.0),
                (icons, normal, 12.0),
            ]
            .into_iter()
            .map(|(name, weight, size): (PCWSTR, _, f32)| {
                let f = write.CreateTextFormat(
                    name,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let dots = write.CreateEllipsisTrimmingSign(&f)?;
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                f.SetTrimming(&trim, &dots)?;
                Ok(f)
            })
            .collect::<Result<Vec<_>>>()?;
            let dc = CreateCompatibleDC(None);
            Ok(Gfx { write, rt, brush, fonts, dc, stock: Default::default(), dib: Default::default(), bits: std::ptr::null_mut(), size: (0, 0) })
        }
    }

    /// Starts a frame of `w` x `h` physical pixels; drawing is in 96-dpi units.
    pub fn begin(&mut self, w: i32, h: i32, scale: f32, background: u32) -> Result<()> {
        unsafe {
            if self.size != (w, h) {
                self.release();
                let mut info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                self.dib = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
                self.stock = SelectObject(self.dc, self.dib.into());
                self.bits = bits as _;
                self.size = (w, h);
            }
            self.rt.BindDC(self.dc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            self.rt.SetDpi(96.0 * scale, 96.0 * scale);
            self.rt.BeginDraw();
            self.rt.Clear(Some(&color(background)));
        }
        Ok(())
    }

    /// Finishes the frame and copies it, alpha included, to the window.
    /// `opacity` below 1 lets more of the backdrop through.
    pub fn end(&mut self, hwnd: HWND, opacity: f32) {
        unsafe {
            let _ = self.rt.EndDraw(None, None);
            if opacity < 1.0 {
                let _ = GdiFlush();
                let k = (opacity.max(0.0) * 256.0) as u32;
                let len = self.size.0 as usize * self.size.1 as usize * 4;
                for b in std::slice::from_raw_parts_mut(self.bits, len) {
                    *b = (*b as u32 * k >> 8) as u8;
                }
            }
            let dc = GetDC(Some(hwnd));
            let _ = BitBlt(dc, 0, 0, self.size.0, self.size.1, Some(self.dc), 0, 0, SRCCOPY);
            ReleaseDC(Some(hwnd), dc);
        }
    }

    /// Frees the frame bitmap (while the window is hidden, or to resize).
    pub fn release(&mut self) {
        if self.size != (0, 0) {
            unsafe {
                SelectObject(self.dc, self.stock);
                let _ = DeleteObject(self.dib.into());
            }
            self.size = (0, 0);
        }
    }

    pub fn fill(&self, r: Rect, radius: f32, argb: u32) {
        unsafe {
            self.brush.SetColor(&color(argb));
            if radius > 0.0 {
                let r = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
                self.rt.FillRoundedRectangle(&r, &self.brush);
            } else {
                self.rt.FillRectangle(&r.d2d(), &self.brush);
            }
        }
    }

    /// A one-unit border just inside `r`.
    pub fn stroke(&self, r: Rect, radius: f32, argb: u32) {
        unsafe {
            self.brush.SetColor(&color(argb));
            let r = D2D1_ROUNDED_RECT { rect: r.inset(0.5, 0.5).d2d(), radiusX: radius, radiusY: radius };
            self.rt.DrawRoundedRectangle(&r, &self.brush, 1.0, None);
        }
    }

    pub fn text(&self, s: &str, r: Rect, font: Font, align: Align, argb: u32) {
        self.text16(&s.encode_utf16().collect::<Vec<_>>(), r, font, align, argb);
    }

    pub fn text16(&self, s: &[u16], r: Rect, font: Font, align: Align, argb: u32) {
        let f = &self.fonts[font as usize];
        unsafe {
            let _ = f.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            self.brush.SetColor(&color(argb));
            let opt = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            self.rt.DrawText(s, f, &r.d2d(), &self.brush, opt, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn icon(&self, glyph: char, r: Rect, font: Font, argb: u32) {
        self.text(glyph.encode_utf8(&mut [0; 4]), r, font, Align::Center, argb);
    }

    fn layout(&self, s: &[u16], font: Font) -> Result<IDWriteTextLayout> {
        let f = &self.fonts[font as usize];
        unsafe {
            f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            self.write.CreateTextLayout(s, f, 1e6, 100.0)
        }
    }

    /// Horizontal position of a caret before UTF-16 unit `at`.
    pub fn caret_x(&self, s: &[u16], at: usize, font: Font) -> f32 {
        let (mut x, mut y, mut m) = (0.0, 0.0, DWRITE_HIT_TEST_METRICS::default());
        if let Ok(l) = self.layout(s, font) {
            unsafe {
                let _ = l.HitTestTextPosition(at as u32, false, &mut x, &mut y, &mut m);
            }
        }
        x
    }

    pub fn width(&self, s: &str, font: Font) -> f32 {
        let s: Vec<u16> = s.encode_utf16().collect();
        self.caret_x(&s, s.len(), font)
    }

    /// The caret position nearest to `x`.
    pub fn index_at(&self, s: &[u16], x: f32, font: Font) -> usize {
        let (mut trail, mut inside) = (Default::default(), Default::default());
        let mut m = DWRITE_HIT_TEST_METRICS::default();
        if let Ok(l) = self.layout(s, font) {
            unsafe {
                let _ = l.HitTestPoint(x, 50.0, &mut trail, &mut inside, &mut m);
            }
        }
        (m.textPosition as usize + if trail.as_bool() { m.length as usize } else { 0 }).min(s.len())
    }

    pub fn clip(&self, r: Rect) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) }
    }
    pub fn unclip(&self) {
        unsafe { self.rt.PopAxisAlignedClip() }
    }

    pub fn bitmap(&self, px: &[u8], size: u32) -> Option<ID2D1Bitmap> {
        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0 };
        let dim = D2D_SIZE_U { width: size, height: size };
        let rt: ID2D1RenderTarget = self.rt.cast().ok()?;
        unsafe { rt.CreateBitmap(dim, Some(px.as_ptr() as _), size * 4, &props).ok() }
    }

    /// Snapped to whole pixels, so icons stay sharp at every display scale.
    pub fn image(&self, b: &ID2D1Bitmap, r: Rect, scale: f32) {
        let snap = |v: f32| (v * scale).round() / scale;
        let r = rect(snap(r.x), snap(r.y), snap(r.w), snap(r.h));
        unsafe {
            self.rt.DrawBitmap(b, Some(&r.d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        self.release();
        unsafe {
            let _ = DeleteDC(self.dc);
        }
    }
}
