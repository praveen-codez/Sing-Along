//! Draws the lyric card with Direct2D + DirectWrite into a transparent,
//! layered window. Software rendering into a small bitmap: no GPU process,
//! no browser, a few MB of memory.

use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use sing_along::settings::{Background, Settings};

/// Everything the card shows in one frame.
#[derive(Clone, PartialEq)]
pub struct Content {
    pub info: String,
    pub current: String,
    /// Byte-free word boundaries: UTF-16 offset where each word starts.
    pub word_offsets: Vec<u32>,
    pub current_dim: bool,
    pub next: String,
}

/// Which part of the current line is coloured in.
#[derive(Clone, Copy, PartialEq)]
pub enum FillTo {
    Nothing,
    /// Word index and progress through it.
    Word(usize, f32),
    All,
}

struct LineView {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    /// Left and right edge of each word.
    words: Vec<(f32, f32)>,
}

pub struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    size: (i32, i32),
    scale: f32,
    white: ID2D1SolidColorBrush,
    shadow: ID2D1SolidColorBrush,
    card: ID2D1SolidColorBrush,
    gradient: ID2D1LinearGradientBrush,
    // Cached text for the content on screen.
    content: Option<Content>,
    info: Option<LineView>,
    current: Option<LineView>,
    next: Option<LineView>,
    previous: Option<(LineView, bool)>,
    changed_at: Instant,
    card_alpha: f32,
    last_frame: Instant,
    last_signature: Option<(u64, i32, i32, i32)>,
}

const FONT: windows::core::PCWSTR = w!("Segoe UI");
/// Line change animation length.
const TRANSITION_MS: f32 = 360.0;
/// Card fade in/out length.
const FADE_MS: f32 = 350.0;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

impl Renderer {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // Software: no GPU device, and no copy back from the GPU per frame.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = d2d.CreateDCRenderTarget(&props)?;
            // ClearType needs an opaque background; grayscale works on glass.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let white = target.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 1.0), None)?;
            let shadow = target.CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.55), None)?;
            let card = target.CreateSolidColorBrush(&color(0.047, 0.04, 0.094, 0.45), None)?;
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: color(1.0, 0.827, 0.431, 1.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: color(1.0, 0.494, 0.714, 1.0),
                },
            ];
            let stops = target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )?;
            let gradient = target.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                    startPoint: Vector2 { x: 0.0, y: 0.0 },
                    endPoint: Vector2 { x: 100.0, y: 0.0 },
                },
                None,
                &stops,
            )?;
            let dc = CreateCompatibleDC(None);
            Ok(Self {
                d2d,
                dwrite,
                target,
                dc,
                bitmap: HBITMAP::default(),
                old_bitmap: HGDIOBJ::default(),
                size: (0, 0),
                scale: 1.0,
                white,
                shadow,
                card,
                gradient,
                content: None,
                info: None,
                current: None,
                next: None,
                previous: None,
                changed_at: Instant::now(),
                card_alpha: 0.0,
                last_frame: Instant::now(),
                last_signature: None,
            })
        }
    }

    /// Resizes the drawing surface (window size in pixels, `scale` = DPI × size setting).
    pub fn resize(&mut self, width: i32, height: i32, scale: f32) -> Result<()> {
        if self.size == (width, height) && self.scale == scale {
            return Ok(());
        }
        unsafe {
            if !self.bitmap.is_invalid() {
                SelectObject(self.dc, self.old_bitmap);
                let _ = DeleteObject(self.bitmap.into());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            self.bitmap =
                CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            self.old_bitmap = SelectObject(self.dc, self.bitmap.into());
            let rect = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            self.target.BindDC(self.dc, &rect)?;
        }
        self.size = (width, height);
        self.scale = scale;
        // Text sizes depend on the scale: rebuild on the next frame.
        self.content = None;
        self.last_signature = None;
        Ok(())
    }

    fn format(&self, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            let f = self.dwrite.CreateTextFormat(
                FONT,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        }
    }

    /// Lays out one line, shrinking the font if it does not fit `max_width`.
    fn line(
        &self,
        text: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        max_width: f32,
        offsets: &[u32],
    ) -> Result<Option<LineView>> {
        if text.is_empty() {
            return Ok(None);
        }
        let wide = utf16(text);
        let mut size = size * self.scale;
        for _ in 0..3 {
            let format = self.format(size, weight)?;
            let layout = unsafe {
                self.dwrite
                    .CreateTextLayout(&wide, &format, 100_000.0, 1000.0)?
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut m)? };
            if m.widthIncludingTrailingWhitespace > max_width && size > 10.0 {
                size *= (max_width / m.widthIncludingTrailingWhitespace).max(0.5) * 0.98;
                continue;
            }
            let x_at = |pos: u32| -> f32 {
                let (mut x, mut y) = (0.0, 0.0);
                let mut hit = DWRITE_HIT_TEST_METRICS::default();
                unsafe {
                    let _ = layout.HitTestTextPosition(pos, false, &mut x, &mut y, &mut hit);
                }
                x
            };
            let width = m.width;
            let words = offsets
                .iter()
                .enumerate()
                .map(|(i, &o)| {
                    let end = offsets.get(i + 1).map(|&n| x_at(n)).unwrap_or(width);
                    (x_at(o), end)
                })
                .collect();
            return Ok(Some(LineView {
                layout,
                width,
                height: m.height,
                words,
            }));
        }
        Ok(None)
    }

    fn rebuild(&mut self, c: &Content) -> Result<()> {
        let max = self.size.0 as f32 - 64.0 * self.scale;
        let old = self.current.take();
        let old_dim = self.content.as_ref().is_some_and(|o| o.current_dim);
        let changed = self.content.as_ref().is_none_or(|o| o.current != c.current);
        self.info = self.line(&c.info, 13.0, DWRITE_FONT_WEIGHT_NORMAL, max, &[])?;
        let weight = if c.current_dim {
            DWRITE_FONT_WEIGHT_MEDIUM
        } else {
            DWRITE_FONT_WEIGHT_BOLD
        };
        let size = if c.current_dim { 26.0 } else { 40.0 };
        self.current = self.line(&c.current, size, weight, max, &c.word_offsets)?;
        self.next = self.line(&c.next, 20.0, DWRITE_FONT_WEIGHT_MEDIUM, max, &[])?;
        if changed {
            self.previous = old.map(|v| (v, old_dim));
            self.changed_at = Instant::now();
        } else {
            self.previous = None;
        }
        self.content = Some(c.clone());
        Ok(())
    }

    /// Draws a frame if anything visible changed. `visible` fades the card.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        hwnd: HWND,
        origin: POINT,
        content: &Content,
        fill: FillTo,
        visible: bool,
        settings: &Settings,
        content_version: u64,
    ) -> Result<()> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32() * 1000.0;
        self.last_frame = now;
        let target_alpha = if visible { 1.0 } else { 0.0 };
        let step = dt / FADE_MS;
        self.card_alpha = if self.card_alpha < target_alpha {
            (self.card_alpha + step).min(target_alpha)
        } else {
            (self.card_alpha - step).max(target_alpha)
        };

        // While fading out, keep the old text so it fades with the card.
        if visible && self.content.as_ref() != Some(content) {
            self.rebuild(content)?;
            self.last_signature = None;
        }
        let t =
            (now.duration_since(self.changed_at).as_secs_f32() * 1000.0 / TRANSITION_MS).min(1.0);
        if t >= 1.0 {
            self.previous = None;
        }

        let (fill_word, fill_p) = match fill {
            FillTo::Nothing => (-1, 0.0),
            FillTo::Word(w, p) => (w as i32, p),
            FillTo::All => (i32::MAX, 1.0),
        };
        // Skip the frame entirely when it would look the same as the last.
        let signature = (
            content_version,
            fill_word,
            (fill_p * 400.0) as i32,
            ((self.card_alpha * 100.0) as i32) * 1000 + (t * 100.0) as i32,
        );
        if self.last_signature == Some(signature) {
            return Ok(());
        }
        self.last_signature = Some(signature);

        unsafe {
            let rt = &self.target;
            rt.BeginDraw();
            rt.Clear(Some(&color(0.0, 0.0, 0.0, 0.0)));
            if self.card_alpha > 0.0 {
                self.paint(fill, t, settings);
            }
            rt.SetTransform(&Matrix3x2::identity());
            if let Err(e) = rt.EndDraw(None, None) {
                // The surface was lost (rare with software rendering): rebind.
                self.size = (0, 0);
                return Err(e);
            }

            let (w, h) = self.size;
            let screen = GetDC(None);
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let res = UpdateLayeredWindow(
                hwnd,
                Some(screen),
                Some(&origin),
                Some(&SIZE { cx: w, cy: h }),
                Some(self.dc),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            res
        }
    }

    unsafe fn paint(&self, fill: FillTo, t: f32, settings: &Settings) {
        let rt = &self.target;
        let s = self.scale;
        let a = self.card_alpha;
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let pad_x = 32.0 * s;
        let pad_y = 14.0 * s;
        let gap = 4.0 * s;

        let heights = [
            self.info.as_ref().map_or(13.0 * s, |v| v.height),
            self.current.as_ref().map_or(40.0 * s, |v| v.height),
            self.next.as_ref().map_or(0.0, |v| v.height),
        ];
        let widths = [&self.info, &self.current, &self.next]
            .iter()
            .filter_map(|v| v.as_ref().map(|v| v.width))
            .fold(0.0f32, f32::max);
        let card_w = (widths + 2.0 * pad_x).min(w);
        let card_h = (heights.iter().sum::<f32>() + 2.0 * gap + 2.0 * pad_y).min(h);
        let top_anchor = settings.position == sing_along::settings::Position::Top;
        let card_x = (w - card_w) / 2.0;
        let slide = (1.0 - a) * 12.0 * s;
        let card_y = if top_anchor {
            slide
        } else {
            h - card_h - slide
        };
        let center = w / 2.0;

        unsafe {
            let bg = match settings.background {
                Background::None => 0.0,
                b => b.alpha(),
            };
            if bg > 0.0 {
                self.card.SetOpacity(bg * a);
                let rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: card_x,
                        top: card_y,
                        right: card_x + card_w,
                        bottom: card_y + card_h,
                    },
                    radiusX: 22.0 * s,
                    radiusY: 22.0 * s,
                };
                rt.FillRoundedRectangle(&rect, &self.card);
            }

            let mut y = card_y + pad_y;
            if let Some(info) = &self.info {
                self.text(info, center - info.width / 2.0, y, 0.55 * a, false);
            }
            y += heights[0] + gap;

            let cur_y = y;
            let rise = 14.0 * s;
            let e = ease_out(t);
            if let Some((prev, dim)) = &self.previous {
                // The old line drifts up and fades out...
                let op = (1.0 - e) * a * if *dim { 0.75 } else { 1.0 };
                self.text(prev, center - prev.width / 2.0, cur_y - e * rise, op, true);
            }
            if let Some(cur) = &self.current {
                // ...while the new one rises into place.
                let dim = self.content.as_ref().is_some_and(|c| c.current_dim);
                let op = e * a * if dim { 0.75 } else { 0.92 };
                let x = center - cur.width / 2.0;
                let yy = cur_y + (1.0 - e) * rise;
                self.text(cur, x, yy, op, true);
                if !dim {
                    self.fill(cur, x, yy, fill, e * a);
                }
            }
            y += heights[1] + gap;
            if let Some(next) = &self.next {
                self.text(
                    next,
                    center - next.width / 2.0,
                    y + (1.0 - e) * rise * 0.5,
                    0.5 * a * e.max(0.4),
                    true,
                );
            }
        }
    }

    /// Draws text in white with a soft shadow underneath.
    unsafe fn text(&self, v: &LineView, x: f32, y: f32, opacity: f32, shadow: bool) {
        if opacity <= 0.0 {
            return;
        }
        let rt = &self.target;
        unsafe {
            if shadow {
                self.shadow.SetOpacity(opacity);
                rt.DrawTextLayout(
                    Vector2 {
                        x: x + 1.0,
                        y: y + 2.0,
                    },
                    &v.layout,
                    &self.shadow,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            self.white.SetOpacity(opacity);
            rt.DrawTextLayout(
                Vector2 { x, y },
                &v.layout,
                &self.white,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    /// Colours the sung part of the line: the same text drawn again with the
    /// gradient, clipped to where the singing has got to.
    unsafe fn fill(&self, v: &LineView, x: f32, y: f32, fill: FillTo, opacity: f32) {
        let upto = match fill {
            FillTo::Nothing => return,
            FillTo::All => v.width,
            FillTo::Word(i, p) => match v.words.get(i) {
                Some(&(l, r)) => l + (r - l) * p,
                None => v.width,
            },
        };
        if upto <= 0.0 {
            return;
        }
        let rt = &self.target;
        unsafe {
            self.gradient.SetStartPoint(Vector2 { x, y });
            self.gradient.SetEndPoint(Vector2 {
                x: x + v.width.max(1.0),
                y,
            });
            self.gradient.SetOpacity(opacity);
            let clip = D2D_RECT_F {
                left: x - 2.0,
                top: y - 10.0,
                right: x + upto,
                bottom: y + v.height + 10.0,
            };
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            rt.DrawTextLayout(
                Vector2 { x, y },
                &v.layout,
                &self.gradient,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            rt.PopAxisAlignedClip();
        }
    }

    /// Whether an animation is still running (so frames must keep coming).
    pub fn animating(&self, visible: bool) -> bool {
        let fading = if visible {
            self.card_alpha < 1.0
        } else {
            self.card_alpha > 0.0
        };
        fading
            || self.previous.is_some()
            || self.changed_at.elapsed().as_secs_f32() * 1000.0 < TRANSITION_MS
    }

    /// Makes the next `draw` paint even if nothing seems to have changed.
    pub fn invalidate(&mut self) {
        self.last_signature = None;
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            if !self.bitmap.is_invalid() {
                SelectObject(self.dc, self.old_bitmap);
                let _ = DeleteObject(self.bitmap.into());
            }
            let _ = DeleteDC(self.dc);
        }
        let _ = &self.d2d;
    }
}
