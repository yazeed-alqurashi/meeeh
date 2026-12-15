//! Drawing primitives, shared resources (text formats, icon geometries) and the hit model.

use crate::gfx::Factories;
use crate::store::Platform;
use crate::svgpath;
use crate::theme::{self as th, mix};
use std::collections::HashMap;
use windows::core::{w, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Rect {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Rect {
    pub const fn new(l: f32, t: f32, r: f32, b: f32) -> Self {
        Self { l, t, r, b }
    }
    pub fn xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self::new(x, y, x + w, y + h)
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b }
    }
    pub fn w(&self) -> f32 {
        self.r - self.l
    }
    pub fn h(&self) -> f32 {
        self.b - self.t
    }
    pub fn cx(&self) -> f32 {
        (self.l + self.r) / 2.0
    }
    pub fn cy(&self) -> f32 {
        (self.t + self.b) / 2.0
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.l + dx, self.t + dy, self.r - dx, self.b - dy)
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect::new(self.l.max(o.l), self.t.max(o.t), self.r.min(o.r), self.b.min(o.b))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Home,
    Platform(Platform),
    QuickActions,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Toggle {
    StartWithWindows,
    Tray,
    CloseAfterSwitch,
    Streamer,
    AutoUpdate,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    OpenPlatform(Platform),
    Back,
    Add,
    Toggle(Toggle),
    DimSlider,
    ChangeBackground,
    /// Opens the background editor (live preview, Apply / Cancel).
    AdjustBackground,
    BgMode(u8),
    BgSlider(u8),
    BgAutoPosition,
    BgDefaults,
    /// Riot Games page tab: 0 = Accounts, 1 = Crosshairs.
    RiotTab(u8),
    CrossCategory(u8),
    ResetBackground,
    ChangeIcon,
    ResetIcon,
    Backup,
    Restore,
    Licenses,
    Launch(Platform),
    LastUsed(Platform),
    ClearClipboard,
    CloseLaunchers,
    ModalButton(u8),
    MenuItem(u8),
    CancelPaste,
    CheckUpdates,
    RestartToUpdate,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    None,
    Caption,
    Minimize,
    Maximize,
    Close,
    Nav(u8),
    Act(Action),
    Row(u16),
    Star(u16),
    More(u16),
    /// A text field inside a modal form.
    Field(u8),
    Search,
    /// Inside a modal panel or menu, but not on a control (swallows clicks).
    Panel,
    /// The dimmed area around a modal or menu.
    Backdrop,
    /// Crosshair card (copies its code), its favourite star, and its menu button.
    Cross(u16),
    CrossStar(u16),
    CrossMore(u16),
}

pub struct Icons {
    pub platforms: [ID2D1PathGeometry1; 3],
    pub nav: [ID2D1PathGeometry1; 3],
    pub chevron: ID2D1PathGeometry1,
    pub back: ID2D1PathGeometry1,
    pub plus: ID2D1PathGeometry1,
    pub star: ID2D1PathGeometry1,
    pub dots: ID2D1PathGeometry1,
    pub search: ID2D1PathGeometry1,
}

pub struct Res {
    pub icons: Icons,
    pub f_nav: IDWriteTextFormat,
    pub f_nav_active: IDWriteTextFormat,
    pub f_title: IDWriteTextFormat,
    pub f_sub: IDWriteTextFormat,
    pub f_body: IDWriteTextFormat,
    pub f_body_semi: IDWriteTextFormat,
    pub f_small: IDWriteTextFormat,
    pub f_center: IDWriteTextFormat,
    pub f_center_semi: IDWriteTextFormat,
    pub f_header: IDWriteTextFormat,
    pub f_wrap: IDWriteTextFormat,
    pub stroke: ID2D1StrokeStyle1,
}

fn text_format(f: &Factories, size: f32, weight: DWRITE_FONT_WEIGHT, center: bool) -> Result<IDWriteTextFormat> {
    unsafe {
        let tf = f.dwrite.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
        tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if center {
            tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        }
        // Long names end with an ellipsis instead of overflowing.
        let sign = f.dwrite.CreateEllipsisTrimmingSign(&tf)?;
        let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        tf.SetTrimming(&trim, &sign)?;
        Ok(tf)
    }
}

fn wrap_format(f: &Factories, size: f32) -> Result<IDWriteTextFormat> {
    unsafe {
        let tf = f.dwrite.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
        tf.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        Ok(tf)
    }
}

fn gear_points() -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(32);
    let teeth = 8;
    let step = std::f32::consts::TAU / teeth as f32;
    for i in 0..teeth {
        let a = i as f32 * step;
        for (da, r) in [(-0.30, 6.6), (-0.17, 8.6), (0.17, 8.6), (0.30, 6.6)] {
            let ang = a + da * step * 1.6;
            pts.push((r * ang.cos(), r * ang.sin()));
        }
    }
    pts
}

fn circle(r: f32, cx: f32, cy: f32, n: usize) -> Vec<(f32, f32)> {
    (0..n)
        .map(|i| {
            let a = i as f32 * std::f32::consts::TAU / n as f32;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

impl Res {
    pub fn new(f: &Factories) -> Result<Self> {
        let d = crate::assets::svg_path_data;
        let platforms = [
            svgpath::build(&f.d2d, d(crate::assets::STEAM_SVG))?,
            svgpath::build(&f.d2d, d(crate::assets::BATTLENET_SVG))?,
            svgpath::build(&f.d2d, d(crate::assets::RIOT_SVG))?,
        ];
        let pl = |figs: &[(&[(f32, f32)], bool)]| svgpath::polyline(&f.d2d, figs);
        let layers = pl(&[
            (&[(0.0, -7.5), (8.5, -3.2), (0.0, 1.1), (-8.5, -3.2)], true),
            (&[(-8.5, 1.0), (0.0, 5.3), (8.5, 1.0)], false),
            (&[(-8.5, 5.0), (0.0, 9.3), (8.5, 5.0)], false),
        ])?;
        let bolt = pl(&[(&[(2.5, -9.0), (-6.5, 1.5), (-0.5, 1.5), (-2.5, 9.0), (6.5, -1.5), (0.5, -1.5)], true)])?;
        let gear = pl(&[(&gear_points(), true), (&circle(3.0, 0.0, 0.0, 24), true)])?;
        let chevron = pl(&[(&[(-3.0, -6.5), (3.5, 0.0), (-3.0, 6.5)], false)])?;
        let back = pl(&[(&[(3.0, -6.5), (-3.5, 0.0), (3.0, 6.5)], false)])?;
        let plus = pl(&[(&[(-6.0, 0.0), (6.0, 0.0)], false), (&[(0.0, -6.0), (0.0, 6.0)], false)])?;
        let star_pts: Vec<(f32, f32)> = (0..10)
            .map(|i| {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { 7.5 } else { 3.2 };
                (r * a.cos(), r * a.sin() + 0.6)
            })
            .collect();
        let star = pl(&[(&star_pts, true)])?;
        let dots = pl(&[(&circle(1.1, -5.0, 0.0, 10), true), (&circle(1.1, 0.0, 0.0, 10), true), (&circle(1.1, 5.0, 0.0, 10), true)])?;
        let search = pl(&[(&circle(4.6, -1.2, -1.2, 24), true), (&[(2.3, 2.3), (6.0, 6.0)], false)])?;
        let stroke = unsafe {
            f.d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_FLAT,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                    transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
                },
                None,
            )?
        };
        Ok(Self {
            icons: Icons { platforms, nav: [layers, bolt, gear], chevron, back, plus, star, dots, search },
            f_nav: text_format(f, 14.0, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            f_nav_active: text_format(f, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            f_title: text_format(f, 15.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            f_sub: text_format(f, 12.5, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            f_body: text_format(f, 13.5, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            f_body_semi: text_format(f, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            f_small: text_format(f, 11.5, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            f_center: text_format(f, 13.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            f_center_semi: text_format(f, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
            f_header: text_format(f, 16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            f_wrap: wrap_format(f, 13.0)?,
            stroke,
        })
    }
}

/// Immediate-mode drawing helper bound to one frame.
pub struct Canvas<'a> {
    pub dc: &'a ID2D1DeviceContext,
    pub brush: &'a ID2D1SolidColorBrush,
    pub res: &'a Res,
    pub px: f32,
    pub hits: &'a mut Vec<(Rect, Hit)>,
    pub anim: &'a HashMap<Hit, f32>,
    pub hover: Hit,
    pub pressed: Hit,
    /// The embedded Steam logo, decoded for the current scale.
    pub steam_logo: Option<&'a ID2D1Bitmap1>,
}

pub fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

#[derive(Clone, Copy, PartialEq)]
pub enum ButtonKind {
    Normal,
    Primary,
    Danger,
}

impl<'a> Canvas<'a> {
    pub fn hit(&mut self, r: Rect, h: Hit) {
        self.hits.push((r, h));
    }
    /// Eased hover amount (0..1) for an element.
    pub fn hv(&self, h: Hit) -> f32 {
        let t = self.anim.get(&h).copied().unwrap_or(0.0);
        1.0 - (1.0 - t) * (1.0 - t)
    }
    pub fn is_pressed(&self, h: Hit) -> bool {
        self.pressed == h && self.hover == h
    }
    pub fn color(&self, c: D2D1_COLOR_F) {
        unsafe { self.brush.SetColor(&c) };
    }
    pub fn fill(&self, r: Rect, c: D2D1_COLOR_F) {
        self.color(c);
        unsafe { self.dc.FillRectangle(&r.d2d(), self.brush) };
    }
    pub fn round(&self, r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }
    }
    pub fn fill_round(&self, r: Rect, radius: f32, c: D2D1_COLOR_F) {
        self.color(c);
        unsafe { self.dc.FillRoundedRectangle(&self.round(r, radius), self.brush) };
    }
    pub fn stroke_round(&self, r: Rect, radius: f32, c: D2D1_COLOR_F) {
        self.color(c);
        let h = self.px / 2.0;
        let rr = self.round(Rect::new(r.l + h, r.t + h, r.r - h, r.b - h), radius);
        unsafe { self.dc.DrawRoundedRectangle(&rr, self.brush, self.px, None) };
    }
    /// Card-style surface: translucent fill + hairline border, both reacting to hover.
    pub fn surface(&self, r: Rect, radius: f32, hv: f32, pressed: bool) {
        let mut bg = mix(th::CARD_BG, th::CARD_BG_HOVER, hv);
        if pressed {
            bg = mix(bg, th::rgba(0, 0, 0, 0.85), 0.5);
        }
        self.fill_round(r, radius, bg);
        self.stroke_round(r, radius, mix(th::CARD_BORDER, th::CARD_BORDER_HOVER, hv));
    }
    pub fn text(&self, s: &str, fmt: &IDWriteTextFormat, r: Rect, c: D2D1_COLOR_F) {
        self.color(c);
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.dc.DrawText(&wide, fmt, &r.d2d(), self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) };
    }
    pub fn stroke_icon(&self, g: &ID2D1PathGeometry1, cx: f32, cy: f32, scale: f32, c: D2D1_COLOR_F, width: f32) {
        self.color(c);
        unsafe {
            self.dc.SetTransform(&(Matrix3x2::scale(scale, scale) * Matrix3x2::translation(cx, cy)));
            self.dc.DrawGeometry(g, self.brush, width / scale, &self.res.stroke);
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }
    pub fn fill_icon(&self, g: &ID2D1PathGeometry1, cx: f32, cy: f32, scale: f32, c: D2D1_COLOR_F) {
        self.color(c);
        unsafe {
            self.dc.SetTransform(&(Matrix3x2::scale(scale, scale) * Matrix3x2::translation(cx, cy)));
            self.dc.FillGeometry(g, self.brush, None);
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }
    pub fn ellipse(&self, cx: f32, cy: f32, r: f32, c: D2D1_COLOR_F) {
        self.color(c);
        unsafe { self.dc.FillEllipse(&D2D1_ELLIPSE { point: v(cx, cy), radiusX: r, radiusY: r }, self.brush) };
    }
    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: D2D1_COLOR_F, w: f32) {
        self.color(c);
        unsafe { self.dc.DrawLine(v(x0, y0), v(x1, y1), self.brush, w, &self.res.stroke) };
    }
    pub fn clip(&self, r: Rect) {
        unsafe { self.dc.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
    }
    pub fn unclip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() };
    }

    /// Platform mark at (x, cy) with the given size.
    pub fn platform_icon(&self, p: Platform, x: f32, cy: f32, size: f32) {
        let i = p.index();
        if i == 0 {
            if let Some(bmp) = self.steam_logo {
                let r = Rect::xywh(x, cy - size / 2.0, size, size);
                unsafe { self.dc.DrawBitmap(bmp, Some(&r.d2d()), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) };
                return;
            }
            // Steam: white disc, black connecting rod and two rings.
            let rad = size / 2.0;
            let (cx, cy) = (x + rad, cy);
            self.ellipse(cx, cy, rad, th::STEAM_COLOR);
            let ink = th::rgba(10, 10, 10, 1.0);
            let (bx, by) = (cx + 0.26 * rad, cy - 0.20 * rad);
            let (sx, sy) = (cx - 0.40 * rad, cy + 0.30 * rad);
            self.line(sx, sy, bx, by, ink, 0.24 * rad);
            self.ellipse(bx, by, 0.36 * rad, ink);
            self.ellipse(sx, sy, 0.21 * rad, ink);
            self.ellipse(bx, by, 0.25 * rad, th::STEAM_COLOR);
            self.ellipse(sx, sy, 0.10 * rad, th::STEAM_COLOR);
            self.ellipse(bx, by, 0.16 * rad, ink);
        } else {
            let color = [th::STEAM_COLOR, th::BATTLENET_COLOR, th::RIOT_COLOR][i];
            let s = size / 500.0;
            self.color(color);
            unsafe {
                self.dc.SetTransform(&(Matrix3x2::scale(s, s) * Matrix3x2::translation(x, cy - size / 2.0)));
                self.dc.FillGeometry(&self.res.icons.platforms[i], self.brush, None);
                // The outline-style icons have ~10-unit strokes; thicken them for small sizes.
                self.dc.DrawGeometry(&self.res.icons.platforms[i], self.brush, (0.9 / s).min(10.0), &self.res.stroke);
                self.dc.SetTransform(&Matrix3x2::identity());
            }
        }
    }

    /// A small push button with a centered label.
    pub fn button(&mut self, r: Rect, label: &str, hit: Hit, kind: ButtonKind) {
        let hv = self.hv(hit);
        let pressed = self.is_pressed(hit);
        let (bg, border) = match kind {
            ButtonKind::Normal => (mix(th::rgba(255, 255, 255, 0.06), th::rgba(255, 255, 255, 0.12), hv), mix(th::CARD_BORDER, th::CARD_BORDER_HOVER, hv)),
            ButtonKind::Primary => (mix(th::rgba(140, 24, 32, 0.85), th::rgba(170, 30, 38, 1.0), hv), th::rgba(255, 255, 255, 0.10)),
            ButtonKind::Danger => (mix(th::rgba(110, 20, 26, 0.55), th::rgba(170, 30, 38, 0.95), hv), th::rgba(220, 60, 70, 0.35)),
        };
        let bg = if pressed { mix(bg, th::rgba(0, 0, 0, 1.0), 0.25) } else { bg };
        self.fill_round(r, 6.0, bg);
        self.stroke_round(r, 6.0, border);
        self.text(label, &self.res.f_center_semi, r, th::TEXT);
        self.hit(r, hit);
    }

    /// A pill toggle switch.
    pub fn toggle(&mut self, r: Rect, on: bool, hit: Hit) {
        let hv = self.hv(hit);
        let track = Rect::new(r.r - 40.0, r.cy() - 10.0, r.r, r.cy() + 10.0);
        let bg = if on { mix(th::rgba(150, 26, 34, 0.9), th::rgba(178, 30, 38, 1.0), hv) } else { mix(th::rgba(255, 255, 255, 0.10), th::rgba(255, 255, 255, 0.16), hv) };
        self.fill_round(track, 10.0, bg);
        self.stroke_round(track, 10.0, th::rgba(255, 255, 255, if on { 0.10 } else { 0.18 }));
        let kx = if on { track.r - 10.0 } else { track.l + 10.0 };
        self.ellipse(kx, track.cy(), 7.0, if on { th::TEXT } else { th::TEXT_DIM });
        self.hit(r, hit);
    }
}
