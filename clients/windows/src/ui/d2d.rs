//! Hardware-accelerated Direct2D + DirectWrite + per-pixel alpha layered window
//! canvas for Windows 10/11.
//!
//! Provides a clean `Canvas` wrapper so all UI views and transparent overlays
//! render anti-aliased rounded rectangles, Bezier curves, gradients, shadows,
//! and Segoe UI Variable typography without any third-party GUI framework.

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_GAMMA_2_2, D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_QUADRATIC_BEZIER_SEGMENT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SRCCOPY, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, IMAGE_ICON, LR_LOADFROMFILE, LR_SHARED, LoadImageW, SPI_GETWORKAREA, SendMessageW,
    SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETICON,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};
use windows_numerics::Vector2;

use super::theme::{Rgba, TypeStyle};

pub fn to_d2d_color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

pub fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignH {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignV {
    Top,
    Center,
}

/// Shared Direct2D & DirectWrite factories for the UI thread.
pub struct D2DContext {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
}

impl D2DContext {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(|e| format!("DWriteCreateFactory: {e}"))?;
            Ok(Self { d2d, dwrite })
        }
    }

    pub fn text_format(
        &self,
        style: TypeStyle,
        align_h: AlignH,
        align_v: AlignV,
        wrap: bool,
    ) -> Result<IDWriteTextFormat, String> {
        self.custom_text_format(style.size(), style.weight(), style.is_mono(), align_h, align_v, wrap)
    }

    pub fn custom_text_format(
        &self,
        size: f32,
        weight: u32,
        mono: bool,
        align_h: AlignH,
        align_v: AlignV,
        wrap: bool,
    ) -> Result<IDWriteTextFormat, String> {
        let family = if mono {
            w!("Cascadia Mono")
        } else {
            w!("Segoe UI Variable Text")
        };
        unsafe {
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    family,
                    None,
                    DWRITE_FONT_WEIGHT(weight as i32),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )
                .or_else(|_| {
                    let fb = if mono { w!("Consolas") } else { w!("Segoe UI") };
                    self.dwrite.CreateTextFormat(
                        fb,
                        None,
                        DWRITE_FONT_WEIGHT(weight as i32),
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-us"),
                    )
                })
                .map_err(|e| format!("CreateTextFormat: {e}"))?;
            let _ = fmt.SetTextAlignment(match align_h {
                AlignH::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                AlignH::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                AlignH::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = fmt.SetParagraphAlignment(match align_v {
                AlignV::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                AlignV::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            });
            let _ = fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            Ok(fmt)
        }
    }

    pub fn measure_text(&self, text: &str, size: f32, weight: u32, mono: bool, max_width: f32) -> (f32, f32) {
        let Ok(fmt) = self.custom_text_format(size, weight, mono, AlignH::Left, AlignV::Top, max_width < 5000.0) else {
            return (text.len() as f32 * size * 0.55, size * 1.3);
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout): Result<IDWriteTextLayout, _> = self.dwrite.CreateTextLayout(&wide, &fmt, max_width, 4000.0)
            else {
                return (text.len() as f32 * size * 0.55, size * 1.3);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                (m.widthIncludingTrailingWhitespace.ceil(), m.height.ceil())
            } else {
                (text.len() as f32 * size * 0.55, size * 1.3)
            }
        }
    }

    pub fn round_stroke(&self, dashed: bool) -> Option<ID2D1StrokeStyle> {
        unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 4.0,
                dashStyle: if dashed {
                    D2D1_DASH_STYLE_CUSTOM
                } else {
                    D2D1_DASH_STYLE_SOLID
                },
                dashOffset: 0.0,
            };
            let dashes = [4.0f32, 4.0f32];
            self.d2d
                .CreateStrokeStyle(&props, if dashed { Some(&dashes) } else { None })
                .ok()
        }
    }
}

thread_local! {
    static CTX: RefCell<Option<D2DContext>> = const { RefCell::new(None) };
}

pub fn with_d2d<R>(f: impl FnOnce(&D2DContext) -> Result<R, String>) -> Result<R, String> {
    CTX.with(|cell| {
        if cell.borrow().is_none() {
            *cell.borrow_mut() = Some(D2DContext::new()?);
        }
        let guard = cell.borrow();
        f(guard.as_ref().unwrap())
    })
}

/// Offscreen premultiplied BGRA DIB + `ID2D1DCRenderTarget`, flushed to a layered
/// window via `UpdateLayeredWindow` (zero flicker, full per-pixel alpha).
pub struct LayeredSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    rt: ID2D1DCRenderTarget,
    pub width: i32,
    pub height: i32,
}

impl LayeredSurface {
    pub fn new(ctx: &D2DContext, width: i32, height: i32) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("CreateCompatibleDC failed".into());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| {
                let _ = DeleteDC(dc);
                format!("CreateDIBSection: {e}")
            })?;
            let old_obj = SelectObject(dc, HGDIOBJ(bitmap.0));

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = ctx
                .d2d
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget: {e}"))?;
            Ok(Self {
                dc,
                bitmap,
                old_obj,
                rt,
                width: w,
                height: h,
            })
        }
    }

    pub fn resize_if_needed(&mut self, ctx: &D2DContext, width: i32, height: i32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return Ok(());
        }
        *self = Self::new(ctx, w, h)?;
        Ok(())
    }

    pub fn render_and_present(
        &self,
        hwnd: HWND,
        win_x: i32,
        win_y: i32,
        draw: impl FnOnce(&Canvas),
    ) -> Result<(), String> {
        let bound = RECT {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        };
        unsafe {
            self.rt.BindDC(self.dc, &bound).map_err(|e| format!("BindDC: {e}"))?;
            let target: ID2D1RenderTarget = self.rt.cast().map_err(|e| format!("cast rt: {e}"))?;
            target.BeginDraw();
            target.Clear(Some(&to_d2d_color(Rgba::CLEAR)));
            with_d2d(|ctx| {
                let canvas = Canvas { ctx, rt: &target };
                draw(&canvas);
                Ok(())
            })?;
            target.EndDraw(None, None).map_err(|e| format!("EndDraw: {e}"))?;

            let dst = POINT { x: win_x, y: win_y };
            let size = SIZE {
                cx: self.width,
                cy: self.height,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(self.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
        Ok(())
    }

    pub fn paint_to_hdc(&self, dst_hdc: HDC, draw: impl FnOnce(&Canvas)) -> Result<(), String> {
        let bound = RECT {
            left: 0,
            top: 0,
            right: self.width,
            bottom: self.height,
        };
        unsafe {
            self.rt.BindDC(self.dc, &bound).map_err(|e| format!("BindDC: {e}"))?;
            let target: ID2D1RenderTarget = self.rt.cast().map_err(|e| format!("cast rt: {e}"))?;
            target.BeginDraw();
            target.Clear(Some(&to_d2d_color(Rgba::BLACK)));
            with_d2d(|ctx| {
                let canvas = Canvas { ctx, rt: &target };
                draw(&canvas);
                Ok(())
            })?;
            target.EndDraw(None, None).map_err(|e| format!("EndDraw: {e}"))?;
            let _ = BitBlt(dst_hdc, 0, 0, self.width, self.height, Some(self.dc), 0, 0, SRCCOPY);
        }
        Ok(())
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_obj);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Drawing canvas wrapping `ID2D1RenderTarget` + `D2DContext`.
pub struct Canvas<'a> {
    pub ctx: &'a D2DContext,
    pub rt: &'a ID2D1RenderTarget,
}

impl<'a> Canvas<'a> {
    pub fn brush(&self, c: Rgba) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.rt.CreateSolidColorBrush(&to_d2d_color(c), None).ok() }
    }

    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            unsafe { self.rt.FillRectangle(&rect_f(x, y, w, h), &b) };
        }
    }

    pub fn fill_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect_f(x, y, w, h),
                radiusX: r,
                radiusY: r,
            };
            unsafe { self.rt.FillRoundedRectangle(&rr, &b) };
        }
    }

    pub fn stroke_round_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba, width: f32) {
        if let Some(b) = self.brush(c) {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect_f(x, y, w, h),
                radiusX: r,
                radiusY: r,
            };
            unsafe { self.rt.DrawRoundedRectangle(&rr, &b, width, None) };
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, r: f32, c: Rgba) {
        if let Some(b) = self.brush(c) {
            let el = D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: r,
                radiusY: r,
            };
            unsafe { self.rt.FillEllipse(&el, &b) };
        }
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, r: f32, c: Rgba, width: f32) {
        if let Some(b) = self.brush(c) {
            let el = D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: r,
                radiusY: r,
            };
            unsafe { self.rt.DrawEllipse(&el, &b, width, None) };
        }
    }

    pub fn stroke_ellipse(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba, width: f32) {
        if let Some(b) = self.brush(c) {
            let el = D2D1_ELLIPSE {
                point: pt(x + w / 2.0, y + h / 2.0),
                radiusX: w / 2.0,
                radiusY: h / 2.0,
            };
            unsafe { self.rt.DrawEllipse(&el, &b, width, None) };
        }
    }

    pub fn fill_linear_gradient_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        start: [f32; 2],
        end: [f32; 2],
        stops: &[(f32, Rgba)],
    ) {
        let d_stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|(pos, col)| D2D1_GRADIENT_STOP {
                position: *pos,
                color: to_d2d_color(*col),
            })
            .collect();
        unsafe {
            let Ok(coll) = self
                .rt
                .CreateGradientStopCollection(&d_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt(start[0], start[1]),
                endPoint: pt(end[0], end[1]),
            };
            let Ok(brush) = self.rt.CreateLinearGradientBrush(&props, None, &coll) else {
                return;
            };
            if r > 0.0 {
                let rr = D2D1_ROUNDED_RECT {
                    rect: rect_f(x, y, w, h),
                    radiusX: r,
                    radiusY: r,
                };
                self.rt.FillRoundedRectangle(&rr, &brush);
            } else {
                self.rt.FillRectangle(&rect_f(x, y, w, h), &brush);
            }
        }
    }

    pub fn draw_line(&self, a: [f32; 2], b: [f32; 2], c: Rgba, width: f32, dashed: bool) {
        if let Some(brush) = self.brush(c) {
            let style = self.ctx.round_stroke(dashed);
            unsafe {
                self.rt
                    .DrawLine(pt(a[0], a[1]), pt(b[0], b[1]), &brush, width, style.as_ref())
            };
        }
    }

    pub fn build_path(&self, f: impl FnOnce(&PathBuilder)) -> Option<ID2D1PathGeometry> {
        unsafe {
            let geo = self.ctx.d2d.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            let pb = PathBuilder { sink: &sink };
            f(&pb);
            let _ = sink.Close();
            Some(geo)
        }
    }

    pub fn fill_path(&self, geo: &ID2D1PathGeometry, c: Rgba) {
        if let Some(b) = self.brush(c) {
            unsafe { self.rt.FillGeometry(geo, &b, None) };
        }
    }

    pub fn stroke_path(&self, geo: &ID2D1PathGeometry, c: Rgba, width: f32, dashed: bool) {
        if let Some(b) = self.brush(c) {
            let style = self.ctx.round_stroke(dashed);
            unsafe { self.rt.DrawGeometry(geo, &b, width, style.as_ref()) };
        }
    }

    pub fn fill_path_linear_gradient(
        &self,
        geo: &ID2D1PathGeometry,
        start: [f32; 2],
        end: [f32; 2],
        stops: &[(f32, Rgba)],
    ) {
        let d_stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|(pos, col)| D2D1_GRADIENT_STOP {
                position: *pos,
                color: to_d2d_color(*col),
            })
            .collect();
        unsafe {
            let Ok(coll) = self
                .rt
                .CreateGradientStopCollection(&d_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: pt(start[0], start[1]),
                endPoint: pt(end[0], end[1]),
            };
            let Ok(brush) = self.rt.CreateLinearGradientBrush(&props, None, &coll) else {
                return;
            };
            self.rt.FillGeometry(geo, &brush, None);
        }
    }

    pub fn draw_text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        style: TypeStyle,
        c: Rgba,
        align_h: AlignH,
        align_v: AlignV,
        wrap: bool,
    ) {
        self.draw_text_custom(
            text,
            x,
            y,
            w,
            h,
            style.size(),
            style.weight(),
            style.is_mono(),
            c,
            align_h,
            align_v,
            wrap,
        );
    }

    pub fn draw_text_custom(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        size: f32,
        weight: u32,
        mono: bool,
        c: Rgba,
        align_h: AlignH,
        align_v: AlignV,
        wrap: bool,
    ) {
        let Some(brush) = self.brush(c) else {
            return;
        };
        let Ok(fmt) = self.ctx.custom_text_format(size, weight, mono, align_h, align_v, wrap) else {
            return;
        };
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(
                &wide,
                &fmt,
                &rect_f(x, y, w.max(1.0), h.max(1.0)),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn floating_surface(&self, x: f32, y: f32, w: f32, h: f32, r: f32, fill: Rgba, stroke: Rgba, stroke_w: f32) {
        // Soft drop shadow (2 passes) like FloatingSurface in Theme.swift
        self.fill_round_rect(x, y + 4.0, w, h, r, Rgba::BLACK.with_alpha(0.11));
        self.fill_round_rect(x, y + 1.5, w, h, r, Rgba::BLACK.with_alpha(0.14));
        self.fill_round_rect(x, y, w, h, r, fill);
        self.stroke_round_rect(x, y, w, h, r, stroke, stroke_w);
    }
}

pub struct PathBuilder<'a> {
    sink: &'a windows::Win32::Graphics::Direct2D::ID2D1GeometrySink,
}

impl<'a> PathBuilder<'a> {
    pub fn begin_filled(&self, x: f32, y: f32) {
        unsafe { self.sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_FILLED) };
    }
    pub fn begin_hollow(&self, x: f32, y: f32) {
        unsafe { self.sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_HOLLOW) };
    }
    pub fn line_to(&self, x: f32, y: f32) {
        unsafe { self.sink.AddLine(pt(x, y)) };
    }
    pub fn quad_to(&self, cx: f32, cy: f32, ex: f32, ey: f32) {
        unsafe {
            self.sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                point1: pt(cx, cy),
                point2: pt(ex, ey),
            });
        }
    }
    pub fn cubic_to(&self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, ex: f32, ey: f32) {
        unsafe {
            self.sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: pt(c1x, c1y),
                point2: pt(c2x, c2y),
                point3: pt(ex, ey),
            });
        }
    }
    pub fn end_closed(&self) {
        unsafe { self.sink.EndFigure(D2D1_FIGURE_END_CLOSED) };
    }
    pub fn end_open(&self) {
        unsafe { self.sink.EndFigure(D2D1_FIGURE_END_OPEN) };
    }
}

/// Apply DWM rounded corners and dark-mode titlebar to a standard HWND.
/// Avoids DWM blur-behind on opaque/GDI-child windows so child `EDIT` text
/// remains solid and sharp without alpha bleed-through.
pub fn style_window_frame(hwnd: HWND, dark: bool) {
    unsafe {
        let round = DWMWCP_ROUND.0;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let is_dark: i32 = i32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &is_dark as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

/// Convert a desired client `(width, height)` into the exact outer window size
/// required for `CreateWindowExW` given its window styles.
pub fn window_outer_size(client_w: i32, client_h: i32, style: WINDOW_STYLE, ex_style: WINDOW_EX_STYLE) -> (i32, i32) {
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: client_w.max(1),
        bottom: client_h.max(1),
    };
    unsafe {
        if AdjustWindowRectEx(&mut rc, style, false, ex_style).is_ok() {
            return (rc.right - rc.left, rc.bottom - rc.top);
        }
    }
    (client_w + 16, client_h + 39)
}

/// Primary monitor work area (excludes the Windows taskbar).
pub fn work_area() -> RECT {
    let mut rc = RECT::default();
    unsafe {
        if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut RECT as *mut _),
            Default::default(),
        )
        .is_ok()
            && rc.right > rc.left
            && rc.bottom > rc.top
        {
            return rc;
        }
        let sw = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
        );
        let sh = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
        );
        RECT {
            left: 0,
            top: 0,
            right: sw.max(800),
            bottom: (sh - 48).max(500),
        }
    }
}

/// Set a native placeholder cue banner on a Win32 `EDIT` control (stays visible
/// even when focused until the user starts typing).
pub fn set_edit_cue_banner(edit_hwnd: HWND, text: &str) {
    const EM_SETCUEBANNER: u32 = 0x1501;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::SendMessageW(
            edit_hwnd,
            EM_SETCUEBANNER,
            Some(windows::Win32::Foundation::WPARAM(1)),
            Some(windows::Win32::Foundation::LPARAM(wide.as_ptr() as isize)),
        );
    }
}

/// Attach Freefall's brand favicon (`ICON_BIG` 32px + `ICON_SMALL` 16px) to `hwnd`
/// so titlebar, taskbar, and Alt+Tab never show the generic white page icon.
pub fn apply_window_icon(hwnd: HWND) {
    const ICON_SMALL: usize = 0;
    const ICON_BIG: usize = 1;
    unsafe {
        let hinst: Option<HMODULE> = GetModuleHandleW(None).ok();
        let res_id = PCWSTR(1usize as *const u16);
        let load = |size: i32| -> Option<isize> {
            if let Some(m) = hinst
                && let Ok(h) = LoadImageW(Some(m.into()), res_id, IMAGE_ICON, size, size, LR_SHARED)
                && !h.0.is_null()
            {
                return Some(h.0 as isize);
            }
            for p in find_ico_paths() {
                let wpath = HSTRING::from(p.to_string_lossy().as_ref());
                if let Ok(h) = LoadImageW(None, &wpath, IMAGE_ICON, size, size, LR_LOADFROMFILE)
                    && !h.0.is_null()
                {
                    return Some(h.0 as isize);
                }
            }
            None
        };
        if let Some(big) = load(32) {
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG)), Some(LPARAM(big)));
        }
        if let Some(small) = load(16) {
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL)), Some(LPARAM(small)));
        }
    }
}

fn find_ico_paths() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        out.push(dir.join("freefall.ico"));
        if let Some(p) = dir.parent() {
            out.push(p.join("packaging").join("freefall.ico"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        out.push(
            cwd.join("clients")
                .join("windows")
                .join("packaging")
                .join("freefall.ico"),
        );
        out.push(cwd.join("packaging").join("freefall.ico"));
    }
    out
}

/// Convert `Rgba` to Win32 `COLORREF` (`0x00BBGGRR`).
pub fn rgba_to_colorref(c: Rgba) -> COLORREF {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF((b << 16) | (g << 8) | r)
}
