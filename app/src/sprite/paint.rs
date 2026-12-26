//! Draws the sprite, the count and the mute mark into one picture, and hands that to Windows.

use std::ptr::{null, null_mut};

use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, SIZE},
        Graphics::{Gdi::*, GdiPlus::*},
        UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow},
    },
    core::w,
};

use super::pack::Strip;

/// 32 bits per pixel: blue, green, red, alpha, premultiplied. gdipluspixelformats.h
const FORMAT: i32 = 0xE200B;
/// Room around the sprite for the count, the shadow and a cat that swings. In pixels at 100%.
pub const ROOM: f32 = 32.0;

/// What moves on top of the frames of the pack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The size of everything, while the mouse presses it or a toast comes out.
    pub scale: f32,
    /// The width and height of the character, from its feet.
    pub squash: (f32, f32),
    /// Degrees, around the neck.
    pub lean: f32,
    pub alpha: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            scale: 1.0,
            squash: (1.0, 1.0),
            lean: 0.0,
            alpha: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    pub count: usize,
    pub asks: bool,
    pub muted: bool,
    pub dark: bool,
}

/// GDI+ runs from here to the end of the program.
pub fn start() {
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        ..Default::default()
    };
    // SAFETY: both pointers are valid for the call, and no output is asked for.
    unsafe { GdiplusStartup(&mut 0, &input, null_mut()) };
}

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    image: *mut GpBitmap,
    graphics: *mut GpGraphics,
    #[cfg(test)]
    bits: *mut u8,
    pub side: i32,
    /// Pixels of the sprite itself, and per pixel at 100%.
    size: f32,
    zoom: f32,
}

impl Canvas {
    /// `size` is 64 or 96, `zoom` 1.0 at 100%.
    pub fn new(size: u32, zoom: f32) -> Option<Self> {
        let side = ((size as f32 + 2.0 * ROOM) * zoom).ceil() as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side, // from top to bottom
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `bits` belongs to the bitmap, which lives as long as the canvas. Drop frees all of it.
        unsafe {
            let mut bits = null_mut();
            let bitmap =
                CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(null_mut());
            let before = SelectObject(dc, bitmap);
            let (mut image, mut graphics) = (null_mut(), null_mut());
            GdipCreateBitmapFromScan0(side, side, side * 4, FORMAT, bits.cast(), &mut image);
            GdipGetImageGraphicsContext(image.cast(), &mut graphics);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAlias);
            GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
            Some(Self {
                dc,
                bitmap,
                before,
                image,
                graphics,
                #[cfg(test)]
                bits: bits.cast(),
                side,
                size: size as f32 * zoom,
                zoom,
            })
        }
    }

    /// The sprite's own top left corner in the picture.
    pub fn origin(&self) -> i32 {
        (ROOM * self.zoom) as i32
    }

    pub fn draw(&mut self, strip: &Strip, frame: usize, look: &Look, marks: &Marks) {
        let g = self.graphics;
        let (at, side) = (self.origin() as f32, strip.side as i32);
        let across = side * strip.ms.len() as i32;
        let still = Look {
            alpha: look.alpha,
            ..Look::default()
        } == *look;
        // SAFETY: the strip outlives the image made of its pixels, and every other object is freed here.
        unsafe {
            GdipGraphicsClear(g, 0);
            GdipResetWorldTransform(g);
            around(
                g,
                at + self.size / 2.0,
                at + self.size / 2.0,
                (look.scale, look.scale),
                0.0,
            );
            let mut image = null_mut();
            GdipCreateBitmapFromScan0(
                across,
                side,
                across * 4,
                FORMAT,
                strip.pixels.as_ptr(),
                &mut image,
            );
            let mode = if still {
                InterpolationModeNearestNeighbor
            } else {
                InterpolationModeBilinear
            };
            GdipSetInterpolationMode(g, mode);
            let to = (at + (self.size - side as f32) / 2.0).round();
            let middle = at + self.size / 2.0;
            around(g, middle, at + self.size * 0.12, (1.0, 1.0), look.lean);
            around(g, middle, at + self.size, look.squash, 0.0);
            let side = side as f32;
            GdipDrawImageRectRect(
                g,
                image.cast(),
                to,
                to,
                side,
                side,
                side * frame as f32,
                0.0,
                side,
                side,
                UnitPixel,
                null(),
                0,
                null_mut(),
            );
            GdipDisposeImage(image.cast());
            GdipResetWorldTransform(g);
            around(g, middle, middle, (look.scale, look.scale), 0.0);
            if marks.count > 0 {
                self.count(marks);
            }
            if marks.muted {
                self.mute();
            }
            GdipFlush(g, FlushIntentionSync);
        }
    }

    /// The number, 6 pixels past the right edge and 3 below.
    unsafe fn count(&self, marks: &Marks) {
        let (g, k) = (self.graphics, self.zoom);
        let (fill, text, ring) = match (marks.asks, marks.dark) {
            (true, _) => (0xFFFF_C533, 0xFF1D_1400, 0xFF1D_1400),
            (false, true) => (0xFF18_1B1E, 0xFFE8_EAED, 0xFF0B_7A62),
            (false, false) => (0xFFFF_FFFF, 0xFF15_181B, 0xFF0B_7A62),
        };
        let digits: Vec<u16> = marks.count.min(999).to_string().encode_utf16().collect();
        let length = digits.len() as i32;
        // SAFETY: called by draw with valid graphics. Everything made here is freed here.
        unsafe {
            let (mut family, mut font, mut format) = (null_mut(), null_mut(), null_mut());
            GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), &mut family);
            GdipCreateFont(family, 13.5 * k, FontStyleBold, UnitPixel, &mut font);
            GdipCreateStringFormat(0, 0, &mut format);
            GdipSetStringFormatAlign(format, StringAlignmentCenter);
            GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
            let height = 23.0 * k;
            let width = height.max((7.6 * length as f32 + 10.0) * k);
            let origin = self.origin() as f32;
            let (x, y) = (
                origin + self.size + 6.0 * k - width,
                origin + self.size + 3.0 * k - height,
            );
            let edge = 1.5 * k;
            pill(
                g,
                x - edge,
                y - edge,
                width + 2.0 * edge,
                height + 2.0 * edge,
                ring,
            );
            pill(g, x, y, width, height, fill);
            let mut brush = null_mut();
            GdipCreateSolidFill(text, &mut brush);
            // Wider than the pill: GDI+ keeps some room beside the text, and would wrap it.
            let room = RectF {
                X: x - height,
                Y: y,
                Width: width + 2.0 * height,
                Height: height,
            };
            GdipDrawString(
                g,
                digits.as_ptr(),
                length,
                font,
                &room,
                format,
                brush.cast(),
            );
            GdipDeleteBrush(brush.cast());
            GdipDeleteStringFormat(format);
            GdipDeleteFont(font);
            GdipDeleteFontFamily(family);
        }
    }

    /// A bell with a line through it, as in the mockup: 12 of 19 pixels, at the top left.
    unsafe fn mute(&self) {
        let (g, k) = (self.graphics, self.zoom);
        let (x, y) = (
            self.origin() as f32 + 2.0 * k,
            self.origin() as f32 + 2.0 * k,
        );
        let unit = 12.0 / 16.0 * k;
        let (left, top) = (x + 3.5 * k, y + 3.5 * k);
        // SAFETY: as in count.
        unsafe {
            pill(g, x, y, 19.0 * k, 19.0 * k, 0xFF15_181B);
            let (mut path, mut pen) = (null_mut(), null_mut());
            GdipCreatePath(FillModeWinding, &mut path);
            let line = |points: &[(f32, f32)]| {
                GdipStartPathFigure(path);
                for p in points.windows(2) {
                    let at = |(px, py): (f32, f32)| (left + px * unit, top + py * unit);
                    let ((x1, y1), (x2, y2)) = (at(p[0]), at(p[1]));
                    GdipAddPathLine(path, x1, y1, x2, y2);
                }
            };
            line(&[(4.2, 11.0), (4.2, 7.4)]);
            GdipAddPathArc(
                path,
                left + 4.2 * unit,
                top + 3.6 * unit,
                7.6 * unit,
                7.6 * unit,
                180.0,
                122.0,
            );
            line(&[(11.8, 7.5), (11.8, 11.0), (5.0, 11.0)]);
            line(&[(7.0, 13.3), (9.0, 13.3)]);
            line(&[(2.5, 2.5), (13.5, 13.5)]);
            GdipCreatePen1(0xFFFF_FFFF, 1.5 * unit, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
            GdipDeletePath(path);
        }
    }

    /// Puts the picture on the window, with its corner at x, y of the screen.
    pub fn show(&self, window: HWND, x: i32, y: i32, alpha: f32) {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        let size = SIZE {
            cx: self.side,
            cy: self.side,
        };
        // SAFETY: every pointer is valid for the call.
        unsafe {
            UpdateLayeredWindow(
                window,
                null_mut(),
                &POINT { x, y },
                &size,
                self.dc,
                &POINT { x: 0, y: 0 },
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    #[cfg(test)]
    pub fn pixels(&self) -> &[u8] {
        // SAFETY: the bitmap is this large and lives as long as self.
        unsafe { std::slice::from_raw_parts(self.bits, (self.side * self.side * 4) as usize) }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: nothing uses these after this.
        unsafe {
            GdipDeleteGraphics(self.graphics);
            GdipDisposeImage(self.image.cast());
            SelectObject(self.dc, self.before);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

unsafe fn around(g: *mut GpGraphics, x: f32, y: f32, (sx, sy): (f32, f32), turn: f32) {
    // SAFETY: the caller has valid graphics.
    unsafe {
        GdipTranslateWorldTransform(g, x, y, MatrixOrderPrepend);
        GdipRotateWorldTransform(g, turn, MatrixOrderPrepend);
        GdipScaleWorldTransform(g, sx, sy, MatrixOrderPrepend);
        GdipTranslateWorldTransform(g, -x, -y, MatrixOrderPrepend);
    }
}

unsafe fn pill(g: *mut GpGraphics, x: f32, y: f32, width: f32, height: f32, color: u32) {
    // SAFETY: as above.
    unsafe {
        let (mut path, mut brush) = (null_mut(), null_mut());
        GdipCreatePath(FillModeWinding, &mut path);
        GdipAddPathArc(path, x, y, height, height, 90.0, 180.0);
        GdipAddPathArc(path, x + width - height, y, height, height, 270.0, 180.0);
        GdipClosePathFigure(path);
        GdipCreateSolidFill(color, &mut brush);
        GdipFillPath(g, brush.cast(), path);
        GdipDeleteBrush(brush.cast());
        GdipDeletePath(path);
    }
}
