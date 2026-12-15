//! Drawing of every page, overlay and dialog. Hit regions are recorded while drawing.

use super::*;
use crate::theme::{mix, rgba};
use crate::ui::{v, ButtonKind, Canvas};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Matrix3x2;

const TILE_H: f32 = 64.0;
const TILE_MIN_W: f32 = 270.0;
const GAP: f32 = 12.0;
const LIST_TOP: f32 = 112.0;
const PAGE_TOP: f32 = 56.0;
const ROW_H: f32 = 60.0;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl App {
    // ------------------------------------------------------------------ measurement

    pub(super) fn measure(&self, s: &str, fmt: &IDWriteTextFormat) -> f32 {
        self.measure_units(&wide(s), fmt)
    }

    fn measure_units(&self, s: &[u16], fmt: &IDWriteTextFormat) -> f32 {
        unsafe {
            match self.f.dwrite.CreateTextLayout(s, fmt, 10_000.0, 100.0) {
                Ok(l) => {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = l.GetMetrics(&mut m);
                    m.widthIncludingTrailingWhitespace
                }
                Err(_) => 0.0,
            }
        }
    }

    fn wrap_height(&self, s: &str, width: f32) -> f32 {
        unsafe {
            match self.f.dwrite.CreateTextLayout(&wide(s), &self.res.f_wrap, width, 10_000.0) {
                Ok(l) => {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = l.GetMetrics(&mut m);
                    m.height
                }
                Err(_) => 18.0,
            }
        }
    }

    fn draw_wrapped(&self, c: &Canvas, s: &str, x: f32, y: f32, width: f32, color: D2D1_COLOR_F) -> f32 {
        unsafe {
            if let Ok(l) = self.f.dwrite.CreateTextLayout(&wide(s), &self.res.f_wrap, width, 10_000.0) {
                c.color(color);
                c.dc.DrawTextLayout(v(x, y), &l, c.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = l.GetMetrics(&mut m);
                return m.height;
            }
        }
        0.0
    }

    // ------------------------------------------------------------------ preparation (needs &mut self)

    fn ensure_bg_cache(&mut self) -> Result<()> {
        let (style, _) = self.bg_style_now();
        let key = (self.px_w, self.px_h, style);
        if self.bg_key == Some(key) {
            return Ok(()); // already made for this size and style (or there is no picture)
        }
        let Some(dc) = self.dev.as_ref().map(|d| d.dc.clone()) else { return Ok(()) };
        if self.bg_an.is_none() {
            self.bg_an = Some(self.background_bytes().and_then(|b| crate::background::analyze(&self.f, &b).ok()));
            self.bg_bmp = None;
        }
        self.bg_cache = None;
        self.bg_cache_size = (self.px_w, self.px_h);
        self.bg_key = Some(key);
        let Some(Some(an)) = self.bg_an else { return Ok(()) };
        let focus = self.bg_focus();
        let lay = crate::background::layout(&style, focus, an.w, an.h, self.px_w, self.px_h);
        self.bg_anchor = style.position.unwrap_or(focus);
        // Decode only as many pixels as are shown (never more than the picture has, or the device allows).
        let max_px = unsafe { dc.GetMaximumBitmapSize() }.min(16384) as f32;
        let cap = (max_px / an.w.max(an.h) as f32).min(1.0);
        let need = lay.k.min(cap);
        // Exactly the shown size when possible (pixel-exact); a larger copy is reused while zooming out.
        if !matches!(&self.bg_bmp, Some((_, s)) if (*s - need).abs() <= need * 0.002 || (*s > need && *s <= need * 2.0 && self.bg_slider.is_some())) {
            let want = need;
            self.bg_bmp = None;
            self.bg_bmp = self.background_bytes().and_then(|b| crate::background::decode(&self.f, &dc, &b, &an, want).ok()).map(|b| (b, want));
        }
        if let Some((src, sk)) = &self.bg_bmp {
            self.bg_cache = crate::background::render(&dc, src, *sk, &lay, &style, self.scale(), self.px_w, self.px_h).ok();
        }
        Ok(())
    }

    /// Background picture (cover-fit, bottom-anchored), dimming and the top scrim.
    fn draw_background(&self, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, w: f32, h: f32) {
        let s = self.scale();
        unsafe {
            if let Some(bg) = &self.bg_cache {
                let sz = bg.GetSize(); // pixels of a 96-dpi bitmap
                let (cw, ch) = (self.bg_cache_size.0 as f32 / s, self.bg_cache_size.1 as f32 / s);
                // During a live resize the old picture is stretched; otherwise it maps 1:1 to pixels.
                let k = if self.in_sizemove { (w / cw).max(h / ch) } else { 1.0 };
                let (dw, dh) = (sz.width / s * k, sz.height / s * k);
                let (ax, ay) = self.bg_anchor;
                let (l, t) = ((w - dw) * ax, (h - dh) * ay);
                let dst = D2D_RECT_F { left: l, top: t, right: l + dw, bottom: t + dh };
                let mode = if self.in_sizemove { D2D1_INTERPOLATION_MODE_LINEAR } else { D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR };
                dc.DrawBitmap(bg, Some(&dst), 1.0, mode, None, None);
            }
            let (style, dim) = self.bg_style_now();
            // Bright pictures get extra darkness so text, cards and buttons stay readable.
            let dim = match (&self.bg_cache, self.bg_an) {
                (Some(_), Some(Some(a))) => crate::background::readable_dim(a.luma, style.brightness, dim),
                _ => dim,
            };
            brush.SetColor(&rgba(0, 0, 0, dim));
            dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h }, brush);
            let rt: &ID2D1RenderTarget = dc;
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0, 0, 0, th::BG_TOP_SCRIM) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0, 0, 0, 0.0) },
            ];
            if let Ok(coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                if let Ok(g) = rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(0.0, 0.0), endPoint: v(0.0, h * 0.5) }, None, &coll) {
                    dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h * 0.5 }, &g);
                }
            }
        }
    }

    /// Decodes the embedded Steam logo once per scale (largest use is 36 DIP; 2x gives clean downscaling).
    fn prepare_logo(&mut self) {
        let px = (72.0 * self.scale()).ceil() as u32;
        if self.steam_logo.as_ref().is_some_and(|(_, s)| *s == px) {
            return;
        }
        let Some(dev) = self.dev.as_ref() else { return };
        self.steam_logo = images::load_embedded(&self.f, &dev.dc, crate::assets::STEAM_LOGO_PNG, px).ok().map(|b| (b, px));
    }

    /// Previews (one device pixel per game pixel, drawn enlarged without smoothing) for the shown cards.
    fn prepare_crosshairs(&mut self) {
        if !(self.page == Page::Platform(Platform::Riot) && self.riot_tab == 1) {
            return;
        }
        let Some(dc) = self.dev.as_ref().map(|d| d.dc.clone()) else { return };
        for it in self.cross_items() {
            if self.cross_bitmaps.contains_key(&it.code) {
                continue;
            }
            let Ok(x) = crate::crosshair::parse(&it.code) else { continue };
            let (n, rgba) = crate::crosshair::rasterize(&x);
            // straight RGBA -> premultiplied BGRA
            let px: Vec<u8> = rgba
                .chunks_exact(4)
                .flat_map(|p| {
                    let a = p[3] as u32;
                    let m = |v: u8| ((v as u32 * a + 127) / 255) as u8;
                    [m(p[2]), m(p[1]), m(p[0]), p[3]]
                })
                .collect();
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let size = D2D_SIZE_U { width: n as u32, height: n as u32 };
            if let Ok(b) = unsafe { dc.CreateBitmap(size, Some(px.as_ptr() as *const _), n as u32 * 4, &props) } {
                self.cross_bitmaps.insert(it.code.clone(), b);
            }
        }
    }

    fn prepare_licenses(&mut self) {
        if !matches!(self.modal, Some(Modal::Licenses { .. })) {
            return;
        }
        let s = self.scale();
        let (w, h) = (self.px_w as f32 / s, self.px_h as f32 / s);
        let pw = (w - 120.0).clamp(300.0, 760.0) - 48.0;
        if self.licenses_layout.as_ref().is_some_and(|l| (l.0 - pw).abs() < 0.5) {
            return;
        }
        let text = format!("{}\n{}{}", crate::assets::NOTICES, crate::assets::ARTWORK_NOTICE, crate::assets::LICENSE_TEXT);
        unsafe {
            if let Ok(l) = self.f.dwrite.CreateTextLayout(&wide(&text), &self.res.f_wrap, pw, 1_000_000.0) {
                let mut m = DWRITE_TEXT_METRICS::default();
                let _ = l.GetMetrics(&mut m);
                self.licenses_layout = Some((pw, l, m.height));
            }
        }
        let _ = h;
    }

    // ------------------------------------------------------------------ frame

    pub(super) fn draw_frame(&mut self) -> bool {
        if self.ensure_bg_cache().is_err() {
            return false;
        }
        self.prepare_logo();
        self.prepare_crosshairs();
        self.prepare_licenses();
        let Some(dev) = self.dev.as_ref() else { return false };
        let dc = dev.dc.clone();
        let brush = dev.brush.clone();
        let s = self.scale();
        let (w, h) = (self.px_w as f32 / s, self.px_h as f32 / s);
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        let (content_h, view_h, ok);
        unsafe {
            dc.BeginDraw();
            dc.SetTransform(&Matrix3x2::identity());
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.Clear(Some(&rgba(0, 0, 0, 1.0)));
            self.draw_background(&dc, &brush, w, h);
            let mut c = Canvas { dc: &dc, brush: &brush, res: &self.res, px: 1.0 / s, hits: &mut hits, anim: &self.anim, hover: self.hover, pressed: self.pressed, steam_logo: self.steam_logo.as_ref().map(|(b, _)| b) };
            c.hit(Rect::new(0.0, 0.0, w, th::TITLE_H), Hit::Caption);
            self.draw_sidebar(&mut c, h);
            (content_h, view_h) = match self.page {
                Page::Home => self.draw_home(&mut c, w, h),
                Page::Platform(p) => self.draw_platform(&mut c, p, w, h),
                Page::QuickActions => self.draw_quick(&mut c, w, h),
                Page::Settings => self.draw_settings(&mut c, w, h),
            };
            self.draw_caption(&mut c, w);
            self.draw_bottom(&mut c, w, h);
            if let Some(m) = &self.menu {
                self.draw_menu(&mut c, m, w, h);
            }
            if let Some(m) = &self.modal {
                self.draw_modal(&mut c, m, w, h);
            }
            if let Some(b) = &self.busy {
                self.draw_busy(&mut c, b, w, h);
            }
            if !self.maximized {
                c.stroke_round(Rect::new(0.0, 0.0, w, h), 0.0, th::WINDOW_BORDER);
            }
            ok = dc.EndDraw(None, None).is_ok();
        }
        self.hits = hits;
        self.content_h = content_h;
        self.view_h = view_h;
        let max = (content_h - view_h).max(0.0);
        if let Some(sc) = self.scroll.get_mut(&self.page) {
            *sc = sc.min(max);
        }
        ok && self.dev.as_ref().is_some_and(|d| d.present())
    }

    fn page_scroll(&self, content_h: f32, view_h: f32) -> f32 {
        self.scroll.get(&self.page).copied().unwrap_or(0.0).clamp(0.0, (content_h - view_h).max(0.0))
    }

    // ------------------------------------------------------------------ chrome

    fn draw_sidebar(&self, c: &mut Canvas, h: f32) {
        c.fill(Rect::new(0.0, 0.0, th::SIDEBAR_W, h), th::SIDEBAR_BG);
        c.fill(Rect::new(th::SIDEBAR_W - c.px, 0.0, th::SIDEBAR_W, h), th::SIDEBAR_EDGE);
        let active = match self.page {
            Page::Home | Page::Platform(_) => 0,
            Page::QuickActions => 1,
            Page::Settings => 2,
        };
        for (i, label) in ["Accounts", "Quick Actions", "Settings"].iter().enumerate() {
            let r = Rect::xywh(0.0, th::NAV_TOP + i as f32 * th::NAV_ITEM_H, th::SIDEBAR_W - 1.0, th::NAV_ITEM_H);
            let hit = Hit::Nav(i as u8);
            let hv = c.hv(hit);
            if i == active {
                unsafe {
                    let rt: &ID2D1RenderTarget = c.dc;
                    let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: th::ACCENT_TINT }, D2D1_GRADIENT_STOP { position: 1.0, color: rgba(140, 22, 28, 0.0) }];
                    if let Ok(coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                        if let Ok(g) = rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v(r.l, 0.0), endPoint: v(r.r, 0.0) }, None, &coll) {
                            c.dc.FillRectangle(&r.d2d(), &g);
                        }
                    }
                }
                c.fill(Rect::new(0.0, r.t + 6.0, th::NAV_INDICATOR_W, r.b - 6.0), th::ACCENT);
            } else if hv > 0.0 {
                c.fill(r, rgba(255, 255, 255, 0.045 * hv));
            }
            let col = if i == active { th::TEXT } else { mix(th::TEXT_MUTED, th::TEXT, hv) };
            c.stroke_icon(&self.res.icons.nav[i], th::NAV_ICON_X, r.cy(), 0.95, col, 1.5);
            let fmt = if i == active { &self.res.f_nav_active } else { &self.res.f_nav };
            c.text(label, fmt, Rect::new(th::NAV_TEXT_X, r.t, r.r - 8.0, r.b), col);
            c.hit(r, hit);
        }
    }

    fn draw_caption(&self, c: &mut Canvas, w: f32) {
        let bw = th::CAPTION_BTN_W;
        for (i, hit) in [Hit::Minimize, Hit::Maximize, Hit::Close].into_iter().enumerate() {
            let r = Rect::new(w - bw * (3 - i) as f32, 0.0, w - bw * (2 - i) as f32, th::TITLE_H - 8.0);
            let hv = c.hv(hit);
            if hv > 0.0 {
                let col = if hit == Hit::Close { th::CLOSE_HOVER } else { th::CAPTION_HOVER };
                c.fill(r, D2D1_COLOR_F { a: col.a * hv, ..col });
            }
            let col = mix(th::TEXT_DIM, th::TEXT, hv);
            let (cx, cy) = (r.cx(), r.cy());
            let lw = c.px.max(1.0);
            match hit {
                Hit::Minimize => c.line(cx - 5.0, cy, cx + 5.0, cy, col, lw),
                Hit::Maximize => {
                    if self.maximized {
                        c.stroke_round(Rect::new(cx - 5.0, cy - 3.0, cx + 3.0, cy + 5.0), 1.0, col);
                        c.line(cx - 3.0, cy - 5.0, cx + 5.0, cy - 5.0, col, lw);
                        c.line(cx + 5.0, cy - 5.0, cx + 5.0, cy + 3.0, col, lw);
                    } else {
                        c.stroke_round(Rect::new(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0), 1.0, col);
                    }
                }
                _ => {
                    c.line(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, col, lw);
                    c.line(cx - 5.0, cy + 5.0, cx + 5.0, cy - 5.0, col, lw);
                }
            }
            c.hit(r, hit);
        }
    }

    fn content_lr(&self, w: f32) -> (f32, f32) {
        (th::SIDEBAR_W + th::CONTENT_PAD_L, w - th::CONTENT_PAD_R)
    }

    fn columns(avail: f32, min_w: f32, max_cols: usize) -> (usize, f32) {
        let cols = (((avail + GAP) / (min_w + GAP)).floor() as usize).clamp(1, max_cols);
        (cols, (avail - GAP * (cols - 1) as f32) / cols as f32)
    }

    // ------------------------------------------------------------------ home

    fn draw_home(&self, c: &mut Canvas, w: f32, h: f32) -> (f32, f32) {
        let (l, r) = self.content_lr(w);
        let (cols, cw) = Self::columns(r - l, 220.0, 3);
        for (i, p) in Platform::ALL.into_iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            let rc = Rect::xywh(l + col as f32 * (cw + th::CARD_GAP.min(GAP + 4.0)), th::CARDS_TOP + row as f32 * (th::CARD_H + th::CARD_GAP), cw, th::CARD_H);
            let hit = Hit::Act(Action::OpenPlatform(p));
            let hv = c.hv(hit);
            c.surface(rc, th::CARD_RADIUS, hv, c.is_pressed(hit));
            c.platform_icon(p, rc.l + th::CARD_ICON_X, rc.cy(), th::CARD_ICON);
            let n = self.data.platform(p).accounts.len();
            let tx = rc.l + th::CARD_TEXT_X;
            c.text(p.name(), &self.res.f_title, Rect::new(tx, rc.t + 14.0, rc.r - 36.0, rc.t + 40.0), th::TEXT);
            let sub = if n == 1 { "1 Account".to_string() } else { format!("{n} Accounts") };
            c.text(&sub, &self.res.f_sub, Rect::new(tx, rc.t + 38.0, rc.r - 36.0, rc.t + 60.0), th::TEXT_MUTED);
            c.stroke_icon(&self.res.icons.chevron, rc.r - 24.0, rc.cy(), 0.85, mix(th::TEXT_MUTED, th::TEXT, hv), 1.5);
            c.hit(rc, hit);
        }
        (0.0, h)
    }

    // ------------------------------------------------------------------ platform page

    fn draw_field(&self, c: &mut Canvas, r: Rect, f: &TextField, focused: bool, hit: Hit) {
        let hv = c.hv(hit);
        c.fill_round(r, 6.0, rgba(255, 255, 255, 0.05 + 0.02 * hv));
        c.stroke_round(r, 6.0, if focused { rgba(178, 30, 38, 0.9) } else { mix(th::CARD_BORDER, th::CARD_BORDER_HOVER, hv) });
        let inner = Rect::new(r.l + 12.0, r.t, r.r - 12.0, r.b);
        let disp = f.display();
        let caret_x = if disp.is_empty() {
            0.0
        } else {
            unsafe {
                match self.f.dwrite.CreateTextLayout(&disp, &self.res.f_body, 10_000.0, r.h()) {
                    Ok(l) => {
                        let (mut x, mut y) = (0f32, 0f32);
                        let mut m = DWRITE_HIT_TEST_METRICS::default();
                        let _ = l.HitTestTextPosition(f.display_caret() as u32, false, &mut x, &mut y, &mut m);
                        x
                    }
                    Err(_) => 0.0,
                }
            }
        };
        let off = (caret_x - inner.w() + 2.0).max(0.0);
        c.clip(inner);
        if disp.is_empty() {
            c.text(f.placeholder, &self.res.f_body, inner, th::TEXT_MUTED);
        } else {
            if f.all {
                let tw = self.measure_units(&disp, &self.res.f_body);
                c.fill(Rect::new(inner.l - off, r.t + 8.0, inner.l - off + tw, r.b - 8.0), rgba(178, 30, 38, 0.55));
            }
            c.color(th::TEXT);
            unsafe {
                c.dc.DrawText(&disp, &self.res.f_body, &Rect::new(inner.l - off, r.t, inner.r + 10_000.0, r.b).d2d(), c.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            }
        }
        if focused && !f.all {
            let x = (inner.l + caret_x - off).round() + 0.5;
            c.fill(Rect::new(x, r.t + 9.0, x + 1.5, r.b - 9.0), th::TEXT);
        }
        c.unclip();
        c.hit(r, hit);
    }

    fn tile_rect(l: f32, top: f32, cols: usize, tw: f32, k: usize, scroll: f32) -> Rect {
        let (col, row) = (k % cols, k / cols);
        Rect::xywh(l + col as f32 * (tw + GAP), top + row as f32 * (TILE_H + GAP) - scroll, tw, TILE_H)
    }

    fn account_sub(&self, p: Platform, idx: usize) -> (String, bool, bool) {
        let a = &self.data.platform(p).accounts[idx];
        let streamer = self.data.settings.streamer_mode;
        let active = self.active[p.index()].as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&a.id));
        let mut parts: Vec<String> = Vec::new();
        let mut warn = false;
        if active {
            parts.push("Active".into());
        }
        match p {
            Platform::Riot => {
                if !self.riot_saved.contains(&a.id) {
                    parts.push("Sign-in details missing".into());
                    warn = true;
                }
            }
            _ => {
                if !streamer && !a.login.is_empty() && a.login != a.display_name() {
                    parts.push(a.login.clone());
                }
            }
        }
        if !active && a.last_used > 0 {
            parts.push(format!("Used {}", crate::util::time_ago(a.last_used)));
        }
        if parts.is_empty() {
            parts.push(p.name().into());
        }
        (parts.join(" \u{00B7} "), active, warn)
    }

    /// Category chips and a grid of crosshair cards; a click copies the code.
    fn draw_crosshairs(&self, c: &mut Canvas, items: &[crate::app::CrossItem], l: f32, r: f32, h: f32) -> (f32, f32) {
        const CARD_W: f32 = 176.0;
        const CARD_H: f32 = 156.0;
        let mut x = l;
        for (i, label) in crate::app::CROSS_CATEGORIES.iter().enumerate() {
            let w = self.measure(label, &self.res.f_center_semi) + 28.0;
            let rc = Rect::new(x, LIST_TOP, x + w, LIST_TOP + 30.0);
            let hit = Hit::Act(Action::CrossCategory(i as u8));
            let on = self.cross_cat == i as u8;
            if on {
                c.fill_round(rc, 15.0, th::ACCENT);
            } else {
                c.fill_round(rc, 15.0, rgba(255, 255, 255, 0.06 + 0.06 * c.hv(hit)));
            }
            c.text(label, &self.res.f_center_semi, rc, if on { th::TEXT } else { th::TEXT_DIM });
            c.hit(rc, hit);
            x += w + 8.0;
        }
        let top = LIST_TOP + 44.0;
        let list = Rect::new(l - 8.0, top - 4.0, r + 8.0, h - 12.0);
        if items.is_empty() {
            let msg = if !self.search.is_empty() {
                "No crosshairs match your search."
            } else {
                match self.cross_cat {
                    1 => "No favorites yet. Use the star on a crosshair to keep it here.",
                    4 => "No crosshairs of your own yet. Use Add to save one from its code.",
                    _ => "No crosshairs.",
                }
            };
            c.text(msg, &self.res.f_body, Rect::new(l, top + 4.0, r, top + 36.0), th::TEXT_MUTED);
            return (0.0, list.h());
        }
        let (cols, cw) = Self::columns(r - l, CARD_W, 8);
        let rows = items.len().div_ceil(cols);
        let content_h = rows as f32 * (CARD_H + GAP) - GAP + 8.0;
        let view_h = list.h();
        let scroll = self.page_scroll(content_h, view_h);
        let px = c.px; // one device pixel in DIPs
        c.clip(list);
        for (k, it) in items.iter().enumerate() {
            let (row, col) = (k / cols, k % cols);
            let rc = Rect::xywh(l + col as f32 * (cw + GAP), top + row as f32 * (CARD_H + GAP) - scroll, cw, CARD_H);
            if rc.b < list.t || rc.t > list.b {
                continue;
            }
            let card = Hit::Cross(k as u16);
            let (star_h, more_h) = (Hit::CrossStar(k as u16), Hit::CrossMore(k as u16));
            let hv = c.hv(card).max(c.hv(star_h)).max(c.hv(more_h));
            c.surface(rc, 8.0, hv, c.is_pressed(card));
            // preview on a neutral grey, enlarged by a whole number of device pixels (no smoothing)
            let pv = Rect::new(rc.l + 8.0, rc.t + 8.0, rc.r - 8.0, rc.t + 102.0);
            c.fill_round(pv, 6.0, rgba(74, 79, 87, 1.0));
            if let Some(b) = self.cross_bitmaps.get(&it.code) {
                let n = unsafe { b.GetSize() }.width;
                let room = (pv.w().min(pv.h()) - 8.0) / px;
                let zoom = (room / n).floor().clamp(1.0, 3.0);
                let side = n * zoom * px;
                let (cx, cy) = (((pv.cx() / px).round() * px), ((pv.cy() / px).round() * px));
                let half = (n * zoom / 2.0).floor() * px;
                let dst = D2D_RECT_F { left: cx - half, top: cy - half, right: cx - half + side, bottom: cy - half + side };
                c.clip(pv.intersect(&list));
                unsafe { c.dc.DrawBitmap(b, Some(&dst), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None) };
                c.unclip();
            } else {
                c.text("Invalid code", &self.res.f_center_semi, pv, rgba(230, 110, 110, 1.0));
            }
            let copied = self.cross_copied.as_deref() == Some(it.key.as_str());
            if copied {
                let pill = Rect::new(pv.cx() - 42.0, pv.b - 30.0, pv.cx() + 42.0, pv.b - 6.0);
                c.fill_round(pill, 12.0, th::ACCENT);
                c.text("Copied!", &self.res.f_center_semi, pill, th::TEXT);
            }
            // favourite star (and menu for your own crosshairs) in the preview's corner
            let fav = self.data.crosshairs.favorites.contains(&it.key);
            let star = Rect::xywh(pv.r - 30.0, pv.t + 4.0, 26.0, 26.0);
            let shv = c.hv(star_h);
            if fav {
                c.fill_icon(&self.res.icons.star, star.cx(), star.cy(), 0.9, mix(rgba(225, 225, 225, 1.0), th::TEXT, shv));
            } else if hv > 0.0 {
                c.stroke_icon(&self.res.icons.star, star.cx(), star.cy(), 0.9, rgba(200, 200, 200, hv * (0.6 + 0.4 * shv)), 1.2);
            }
            let more = Rect::xywh(pv.l + 4.0, pv.t + 4.0, 26.0, 26.0);
            if it.mine && hv > 0.0 {
                let mhv = c.hv(more_h);
                c.fill_round(more, 6.0, rgba(0, 0, 0, 0.25 + 0.2 * mhv));
                c.fill_icon(&self.res.icons.dots, more.cx(), more.cy(), 0.9, rgba(220, 220, 220, hv));
            }
            // name, description and copy icon
            c.text(&it.name, &self.res.f_body_semi, Rect::new(rc.l + 12.0, rc.t + 108.0, rc.r - 36.0, rc.t + 130.0), th::TEXT);
            c.text(&it.sub, &self.res.f_small, Rect::new(rc.l + 12.0, rc.t + 130.0, rc.r - 12.0, rc.t + 150.0), th::TEXT_MUTED);
            let ic = Rect::xywh(rc.r - 30.0, rc.t + 112.0, 16.0, 16.0);
            let icol = if copied { th::ACCENT } else { mix(th::TEXT_MUTED, th::TEXT, c.hv(card)) };
            c.stroke_round(Rect::new(ic.l + 4.5, ic.t + 0.5, ic.r - 0.5, ic.b - 4.5), 2.0, icol);
            c.stroke_round(Rect::new(ic.l + 0.5, ic.t + 4.5, ic.r - 4.5, ic.b - 0.5), 2.0, icol);
            let vis = rc.intersect(&list);
            if vis.h() > 0.0 {
                c.hit(vis, card);
                let s = star.intersect(&list);
                if s.h() > 0.0 {
                    c.hit(s, star_h);
                }
                let m = more.intersect(&list);
                if it.mine && m.h() > 0.0 {
                    c.hit(m, more_h);
                }
            }
        }
        c.unclip();
        (content_h, view_h)
    }

    fn draw_tile(&self, c: &mut Canvas, p: Platform, idx: usize, pos: usize, k: usize, rc: Rect, clip: &Rect, ghost: bool) {
        let row = Hit::Row(k as u16);
        let hv = if ghost { 1.0 } else { c.hv(row).max(c.hv(Hit::Star(k as u16))).max(c.hv(Hit::More(k as u16))) };
        let a = &self.data.platform(p).accounts[idx];
        let name = self.display_name(p, idx, pos);
        let (sub, active, warn) = self.account_sub(p, idx);
        c.surface(rc, 8.0, hv, !ghost && c.is_pressed(row));
        if active {
            c.stroke_round(rc, 8.0, rgba(178, 30, 38, 0.85));
            c.fill(Rect::new(rc.l, rc.t + 14.0, rc.l + 3.0, rc.b - 14.0), th::ACCENT);
        }
        if ghost {
            c.stroke_round(rc, 8.0, th::ACCENT);
        }
        let tx = rc.l + 20.0;
        let right = rc.r - 72.0;
        c.text(&name, &self.res.f_body_semi, Rect::new(tx, rc.t + 11.0, right, rc.t + 33.0), th::TEXT);
        let mut sx = tx;
        if active {
            c.ellipse(sx + 3.5, rc.t + 43.5, 3.5, th::ACCENT);
            sx += 11.0;
        }
        c.text(&sub, &self.res.f_small, Rect::new(sx, rc.t + 33.0, right, rc.t + 54.0), if warn { rgba(230, 110, 110, 1.0) } else { th::TEXT_MUTED });
        // favorite star and menu button
        let star = Rect::xywh(rc.r - 68.0, rc.cy() - 14.0, 28.0, 28.0);
        let more = Rect::xywh(rc.r - 38.0, rc.cy() - 14.0, 28.0, 28.0);
        let shv = c.hv(Hit::Star(k as u16));
        if a.favorite {
            c.fill_icon(&self.res.icons.star, star.cx(), star.cy(), 0.95, mix(rgba(225, 225, 225, 1.0), th::TEXT, shv));
        } else if hv > 0.0 {
            c.stroke_icon(&self.res.icons.star, star.cx(), star.cy(), 0.95, rgba(170, 170, 170, hv * (0.6 + 0.4 * shv)), 1.2);
        }
        if hv > 0.0 {
            let mhv = c.hv(Hit::More(k as u16));
            if mhv > 0.0 {
                c.fill_round(more, 6.0, rgba(255, 255, 255, 0.08 * mhv));
            }
            c.fill_icon(&self.res.icons.dots, more.cx(), more.cy(), 1.0, rgba(200, 200, 200, hv));
        }
        if !ghost {
            let vis = rc.intersect(clip);
            if vis.h() > 0.0 {
                c.hit(vis, row);
                let s = star.intersect(clip);
                if s.h() > 0.0 {
                    c.hit(s, Hit::Star(k as u16));
                }
                let m = more.intersect(clip);
                if m.h() > 0.0 {
                    c.hit(m, Hit::More(k as u16));
                }
            }
        }
    }

    fn draw_platform(&self, c: &mut Canvas, p: Platform, w: f32, h: f32) -> (f32, f32) {
        let (l, r) = self.content_lr(w);
        // header
        let back = Rect::xywh(l - 8.0, 64.0, 32.0, 32.0);
        let bhv = c.hv(Hit::Act(Action::Back));
        if bhv > 0.0 {
            c.fill_round(back, 6.0, rgba(255, 255, 255, 0.08 * bhv));
        }
        c.stroke_icon(&self.res.icons.back, back.cx(), back.cy(), 0.85, mix(th::TEXT_DIM, th::TEXT, bhv), 1.6);
        c.hit(back, Hit::Act(Action::Back));
        c.platform_icon(p, l + 34.0, back.cy(), 22.0);
        let title_x = l + 66.0;
        let tw = self.measure(p.name(), &self.res.f_header);
        c.text(p.name(), &self.res.f_header, Rect::new(title_x, 64.0, title_x + tw + 4.0, 96.0), th::TEXT);
        let crosshairs = p == Platform::Riot && self.riot_tab == 1;
        let items = if crosshairs { self.cross_items() } else { Vec::new() };
        let n = if crosshairs { items.len() } else { self.data.platform(p).accounts.len() };
        c.text(&format!("{n}"), &self.res.f_sub, Rect::new(title_x + tw + 10.0, 64.0, title_x + tw + 60.0, 96.0), th::TEXT_MUTED);
        // Riot Games: Accounts / Crosshairs tabs
        let mut tabs_w = 0.0;
        if p == Platform::Riot {
            tabs_w = 214.0;
            let tl = title_x + tw + 46.0;
            let tabs = Rect::new(tl, 64.0, tl + 200.0, 96.0);
            c.fill_round(tabs, 8.0, rgba(255, 255, 255, 0.06));
            for (i, label) in ["Accounts", "Crosshairs"].iter().enumerate() {
                let r = Rect::new(tabs.l + 100.0 * i as f32 + 3.0, tabs.t + 3.0, tabs.l + 100.0 * (i as f32 + 1.0) - 3.0, tabs.b - 3.0);
                let hit = Hit::Act(Action::RiotTab(i as u8));
                let on = self.riot_tab == i as u8;
                c.fill_round(r, 6.0, if on { rgba(255, 255, 255, 0.14) } else { rgba(255, 255, 255, 0.07 * c.hv(hit)) });
                c.text(label, &self.res.f_center_semi, r, if on { th::TEXT } else { th::TEXT_DIM });
                c.hit(r, hit);
            }
        }

        let add = Rect::new(r - 92.0, 64.0, r, 96.0);
        c.button(add, "", Hit::Act(Action::Add), ButtonKind::Normal);
        c.stroke_icon(&self.res.icons.plus, add.l + 22.0, add.cy(), 0.75, th::TEXT, 1.6);
        c.text("Add", &self.res.f_center_semi, Rect::new(add.l + 30.0, add.t, add.r - 8.0, add.b), th::TEXT);
        let sw = (r - 92.0 - 12.0 - (title_x + tw + 70.0 + tabs_w)).clamp(120.0, 260.0);
        let search = Rect::new(r - 104.0 - sw, 64.0, r - 104.0, 96.0);
        self.draw_field(c, search, &self.search, self.modal.is_none() && !self.search.is_empty(), Hit::Search);
        if self.search.is_empty() {
            c.stroke_icon(&self.res.icons.search, search.r - 18.0, search.cy(), 0.8, th::TEXT_MUTED, 1.4);
        }

        if crosshairs {
            return self.draw_crosshairs(c, &items, l, r, h);
        }

        // list
        let list = Rect::new(l - 8.0, LIST_TOP - 4.0, r + 8.0, h - 12.0);
        let vis = self.visible(p);
        let (cols, tw) = Self::columns(r - l, TILE_MIN_W, 4);
        let rows = vis.len().div_ceil(cols);
        let content_h = rows as f32 * (TILE_H + GAP) - if rows > 0 { GAP } else { 0.0 } + 8.0;
        let view_h = list.h();
        let scroll = self.page_scroll(content_h, view_h);
        if vis.is_empty() {
            let msg = if !self.search.is_empty() {
                "No matching accounts.".to_string()
            } else {
                match p {
                    Platform::Steam => "No Steam accounts yet. Sign in to Steam once, or use Add.".into(),
                    Platform::BattleNet => "No Battle.net accounts yet. Sign in to Battle.net once, or use Add.".into(),
                    Platform::Riot => "No Riot accounts yet. Use Add to save sign-in details (encrypted on this PC).".into(),
                }
            };
            c.text(&msg, &self.res.f_body, Rect::new(l, LIST_TOP + 8.0, r, LIST_TOP + 40.0), th::TEXT_MUTED);
            return (0.0, view_h);
        }
        c.clip(list);
        let order = self.data.platform(p).display_order();
        let pos_of = |idx: usize| order.iter().position(|&i| i == idx).unwrap_or(0);
        let drag = self.drag.as_ref().filter(|d| d.active);
        for (k, &idx) in vis.iter().enumerate() {
            let rc = Self::tile_rect(l, LIST_TOP, cols, tw, k, scroll);
            if rc.b < list.t || rc.t > list.b {
                continue;
            }
            if let Some(d) = drag {
                if d.from == k {
                    c.fill_round(rc, 8.0, rgba(0, 0, 0, 0.35));
                    c.stroke_round(rc, 8.0, rgba(255, 255, 255, 0.10));
                    c.hit(rc.intersect(&list), Hit::Row(k as u16));
                    continue;
                }
            }
            self.draw_tile(c, p, idx, pos_of(idx), k, rc, &list, false);
            if let Some(d) = drag {
                if d.target == k {
                    let bar = if d.target < d.from { Rect::new(rc.l - 7.0, rc.t + 6.0, rc.l - 4.0, rc.b - 6.0) } else { Rect::new(rc.r + 4.0, rc.t + 6.0, rc.r + 7.0, rc.b - 6.0) };
                    c.fill_round(bar, 1.5, th::ACCENT);
                }
            }
        }
        c.unclip();
        if let Some(d) = drag {
            if let Some(&idx) = vis.get(d.from) {
                let orig = Self::tile_rect(l, LIST_TOP, cols, tw, d.from, scroll);
                let rc = Rect::xywh(orig.l + d.pos.0 - d.start.0, orig.t + d.pos.1 - d.start.1, tw, TILE_H);
                self.draw_tile(c, p, idx, pos_of(idx), d.from, rc, &list, true);
            }
        }
        if content_h > view_h {
            let track_h = view_h - 8.0;
            let bar_h = (track_h * view_h / content_h).max(28.0);
            let y = list.t + 4.0 + (track_h - bar_h) * (scroll / (content_h - view_h));
            c.fill_round(Rect::new(w - 10.0, y, w - 6.0, y + bar_h), 2.0, rgba(255, 255, 255, 0.18));
        }
        (content_h, view_h)
    }

    // ------------------------------------------------------------------ quick actions

    fn section_label(&self, c: &mut Canvas, text: &str, x: f32, y: f32) {
        c.text(text, &self.res.f_small, Rect::new(x, y, x + 400.0, y + 20.0), th::TEXT_MUTED);
    }

    #[allow(clippy::too_many_arguments)]
    fn action_card(&self, c: &mut Canvas, rc: Rect, clip: &Rect, hit: Hit, icon: Option<Platform>, title: &str, sub: &str, enabled: bool) {
        let hv = if enabled { c.hv(hit) } else { 0.0 };
        c.surface(rc, 8.0, hv, enabled && c.is_pressed(hit));
        let mut tx = rc.l + 18.0;
        if let Some(p) = icon {
            c.platform_icon(p, rc.l + 18.0, rc.cy(), 26.0);
            tx = rc.l + 58.0;
        }
        let col = if enabled { th::TEXT } else { th::TEXT_MUTED };
        c.text(title, &self.res.f_body_semi, Rect::new(tx, rc.t + 10.0, rc.r - 12.0, rc.t + 32.0), col);
        c.text(sub, &self.res.f_small, Rect::new(tx, rc.t + 31.0, rc.r - 12.0, rc.t + 52.0), th::TEXT_MUTED);
        if enabled {
            let vis = rc.intersect(clip);
            if vis.h() > 0.0 {
                c.hit(vis, hit);
            }
        }
    }

    fn draw_quick(&self, c: &mut Canvas, w: f32, h: f32) -> (f32, f32) {
        let (l, r) = self.content_lr(w);
        let area = Rect::new(l - 8.0, PAGE_TOP, r + 8.0, h - 8.0);
        let (cols, cw) = Self::columns(r - l, 200.0, 3);
        let ch = 62.0;
        let block = |n: usize| (n.div_ceil(cols)) as f32 * (ch + GAP) - GAP;
        let content_h = 3.0 * 30.0 + block(3) * 2.0 + block(2) + 2.0 * 26.0 + 16.0;
        let view_h = area.h();
        let scroll = self.page_scroll(content_h, view_h);
        c.clip(area);
        let mut y = PAGE_TOP + 12.0 - scroll;
        let place = |i: usize, y: f32| Rect::xywh(l + (i % cols) as f32 * (cw + GAP), y + (i / cols) as f32 * (ch + GAP), cw, ch);

        self.section_label(c, "LAUNCH", l, y);
        y += 26.0;
        for (i, p) in Platform::ALL.into_iter().enumerate() {
            let installed = match p {
                Platform::Steam => self.steam_dir.is_some(),
                Platform::BattleNet => battlenet::exe().is_some(),
                Platform::Riot => riot::client_exe().is_some(),
            };
            let title = if p == Platform::Riot { "Riot Client" } else { p.name() };
            self.action_card(c, place(i, y), &area, Hit::Act(Action::Launch(p)), Some(p), title, if installed { "Start the launcher" } else { "Not installed" }, installed);
        }
        y += block(3) + 30.0;
        self.section_label(c, "SWITCH TO LAST USED", l, y);
        y += 26.0;
        for (i, p) in Platform::ALL.into_iter().enumerate() {
            let pd = self.data.platform(p);
            let last = pd.last_used.as_deref().and_then(|id| pd.find(id)).map(|a| self.account_name(p, &a.id));
            let enabled = last.is_some();
            self.action_card(c, place(i, y), &area, Hit::Act(Action::LastUsed(p)), Some(p), &last.unwrap_or_else(|| "None yet".into()), p.name(), enabled);
        }
        y += block(3) + 30.0;
        self.section_label(c, "TOOLS", l, y);
        y += 26.0;
        self.action_card(c, place(0, y), &area, Hit::Act(Action::ClearClipboard), None, "Clear clipboard", "Removes anything that was copied", true);
        self.action_card(c, place(1, y), &area, Hit::Act(Action::CloseLaunchers), None, "Close launchers", "Asks first if a game is running", true);
        c.unclip();
        (content_h, view_h)
    }

    // ------------------------------------------------------------------ settings

    fn setting_row(&self, c: &mut Canvas, rc: Rect, clip: &Rect, title: &str, desc: &str) {
        c.fill_round(rc, 8.0, th::CARD_BG);
        c.stroke_round(rc, 8.0, th::CARD_BORDER);
        let _ = clip;
        c.text(title, &self.res.f_body_semi, Rect::new(rc.l + 18.0, rc.t + 9.0, rc.r - 260.0, rc.t + 31.0), th::TEXT);
        c.text(desc, &self.res.f_small, Rect::new(rc.l + 18.0, rc.t + 30.0, rc.r - 260.0, rc.t + 51.0), th::TEXT_MUTED);
    }

    fn clipped_button(&self, c: &mut Canvas, r: Rect, clip: &Rect, label: &str, hit: Hit) {
        if r.b < clip.t || r.t > clip.b {
            return;
        }
        let n = c.hits.len();
        c.button(r, label, hit, ButtonKind::Normal);
        if let Some(last) = c.hits.get_mut(n) {
            last.0 = last.0.intersect(clip);
        }
    }

    fn draw_settings(&self, c: &mut Canvas, w: f32, h: f32) -> (f32, f32) {
        let (l, r0) = self.content_lr(w);
        let r = r0.min(l + 780.0);
        let area = Rect::new(l - 8.0, PAGE_TOP, r0 + 8.0, h - 8.0);
        let rows = 4 + 3 + 2 + 1 + if crate::update::configured() { 2 } else { 1 };
        let content_h = 4.0 * 30.0 + rows as f32 * (ROW_H + 8.0) + 16.0;
        let view_h = area.h();
        let scroll = self.page_scroll(content_h, view_h);
        c.clip(area);
        let mut y = PAGE_TOP + 12.0 - scroll;
        let st = &self.data.settings;

        self.section_label(c, "GENERAL", l, y);
        y += 26.0;
        let toggles = [
            (Toggle::StartWithWindows, "Start with Windows", "Opens meeeh minimized when you sign in to Windows", st.start_with_windows),
            (Toggle::Tray, "Minimize to tray", "Minimize and close keep meeeh in the notification area", st.minimize_to_tray),
            (Toggle::CloseAfterSwitch, "Close after switching", "Closes meeeh once an account switch succeeds", st.close_after_switch),
            (Toggle::Streamer, "Streamer Mode", "Hides emails and login names everywhere in meeeh", st.streamer_mode),
        ];
        for (t, title, desc, on) in toggles {
            let rc = Rect::xywh(l, y, r - l, ROW_H);
            self.setting_row(c, rc, &area, title, desc);
            let hit = Hit::Act(Action::Toggle(t));
            let tr = Rect::new(rc.r - 64.0, rc.t, rc.r - 18.0, rc.b);
            let n = c.hits.len();
            c.toggle(tr, on, hit);
            if let Some(last) = c.hits.get_mut(n) {
                // the whole row toggles
                last.0 = rc.intersect(&area);
            }
            y += ROW_H + 8.0;
        }

        y += 4.0;
        self.section_label(c, "APPEARANCE", l, y);
        y += 26.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        self.setting_row(c, rc, &area, "Background dimming", "How dark the background picture is");
        let slider = Rect::new(rc.r - 250.0, rc.t + 14.0, rc.r - 66.0, rc.b - 14.0);
        let track = slider.inset(10.0, 0.0);
        let t = st.background_dim / 0.9;
        let shv = c.hv(Hit::Act(Action::DimSlider)).max(if self.slider_drag { 1.0 } else { 0.0 });
        c.fill_round(Rect::new(track.l, track.cy() - 2.0, track.r, track.cy() + 2.0), 2.0, rgba(255, 255, 255, 0.16));
        c.fill_round(Rect::new(track.l, track.cy() - 2.0, track.l + track.w() * t, track.cy() + 2.0), 2.0, th::ACCENT);
        c.ellipse(track.l + track.w() * t, track.cy(), 7.0 + shv, th::TEXT);
        c.text(&format!("{}%", (st.background_dim * 100.0).round()), &self.res.f_sub, Rect::new(rc.r - 58.0, rc.t, rc.r - 14.0, rc.b), th::TEXT_DIM);
        let s = slider.intersect(&area);
        if s.h() > 0.0 {
            c.hit(s, Hit::Act(Action::DimSlider));
        }
        y += ROW_H + 8.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        let custom = st.custom_background.is_some();
        self.setting_row(c, rc, &area, "Background picture", if custom {
            "Using your own picture"
        } else if crate::assets::BACKGROUND_PNG.is_some() {
            "Using the built-in picture"
        } else {
            "None \u{2014} choose any picture from your PC"
        });
        let b1 = Rect::new(rc.r - 118.0, rc.t + 14.0, rc.r - 18.0, rc.b - 14.0);
        self.clipped_button(c, b1, &area, "Change\u{2026}", Hit::Act(Action::ChangeBackground));
        let mut next = rc.r - 126.0;
        if custom {
            let b2 = Rect::new(next - 80.0, rc.t + 14.0, next, rc.b - 14.0);
            self.clipped_button(c, b2, &area, "Reset", Hit::Act(Action::ResetBackground));
            next -= 88.0;
        }
        if custom || crate::assets::BACKGROUND_PNG.is_some() {
            self.clipped_button(c, Rect::new(next - 92.0, rc.t + 14.0, next, rc.b - 14.0), &area, "Adjust\u{2026}", Hit::Act(Action::AdjustBackground));
        }
        y += ROW_H + 8.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        let own_icon = st.custom_icon.is_some();
        self.setting_row(c, rc, &area, "App icon", if own_icon { "Using your own icon (kept when meeeh updates)" } else { "Using the built-in icon" });
        self.clipped_button(c, Rect::new(rc.r - 118.0, rc.t + 14.0, rc.r - 18.0, rc.b - 14.0), &area, "Change\u{2026}", Hit::Act(Action::ChangeIcon));
        if own_icon {
            self.clipped_button(c, Rect::new(rc.r - 206.0, rc.t + 14.0, rc.r - 126.0, rc.b - 14.0), &area, "Reset", Hit::Act(Action::ResetIcon));
        }
        y += ROW_H + 8.0;

        y += 4.0;
        self.section_label(c, "DATA", l, y);
        y += 26.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        self.setting_row(c, rc, &area, "Backup", "Password-protected file with accounts, pictures and settings");
        self.clipped_button(c, Rect::new(rc.r - 118.0, rc.t + 14.0, rc.r - 18.0, rc.b - 14.0), &area, "Restore\u{2026}", Hit::Act(Action::Restore));
        self.clipped_button(c, Rect::new(rc.r - 226.0, rc.t + 14.0, rc.r - 126.0, rc.b - 14.0), &area, "Back up\u{2026}", Hit::Act(Action::Backup));
        y += ROW_H + 8.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        let folder = if st.streamer_mode { "%LOCALAPPDATA%\\meeeh".to_string() } else { data_dir().to_string_lossy().into_owned() };
        self.setting_row(c, rc, &area, "Data folder", &folder);
        y += ROW_H + 8.0;

        y += 4.0;
        self.section_label(c, "UPDATES", l, y);
        y += 26.0;
        let version = crate::update::VERSION;
        if crate::update::configured() {
            let rc = Rect::xywh(l, y, r - l, ROW_H);
            self.setting_row(c, rc, &area, "Automatic updates", "Installs new signed versions from GitHub in the background");
            let hit = Hit::Act(Action::Toggle(Toggle::AutoUpdate));
            let n = c.hits.len();
            c.toggle(Rect::new(rc.r - 64.0, rc.t, rc.r - 18.0, rc.b), st.auto_update, hit);
            if let Some(last) = c.hits.get_mut(n) {
                last.0 = rc.intersect(&area);
            }
            y += ROW_H + 8.0;
            let rc = Rect::xywh(l, y, r - l, ROW_H);
            let status = match &self.update_state {
                UpdateState::Idle => format!("Version {version}"),
                UpdateState::Checking => format!("Version {version} \u{00B7} checking\u{2026}"),
                UpdateState::UpToDate => format!("Version {version} \u{00B7} up to date"),
                UpdateState::Ready(v) => format!("Version {v} is installed \u{00B7} restart meeeh to use it"),
                UpdateState::Failed(e) => format!("Version {version} \u{00B7} {e}"),
            };
            self.setting_row(c, rc, &area, "Updates", &status);
            let b = Rect::new(rc.r - 178.0, rc.t + 14.0, rc.r - 18.0, rc.b - 14.0);
            if matches!(self.update_state, UpdateState::Ready(_)) {
                self.clipped_button(c, b, &area, "Restart now", Hit::Act(Action::RestartToUpdate));
            } else {
                self.clipped_button(c, b, &area, "Check for updates", Hit::Act(Action::CheckUpdates));
            }
        } else {
            let rc = Rect::xywh(l, y, r - l, ROW_H);
            self.setting_row(c, rc, &area, "Updates", &format!("Version {version} \u{00B7} this build does not update itself"));
        }
        y += ROW_H + 8.0;

        y += 4.0;
        self.section_label(c, "ABOUT", l, y);
        y += 26.0;
        let rc = Rect::xywh(l, y, r - l, ROW_H);
        self.setting_row(c, rc, &area, &format!("meeeh {version}"), "Free software (GPL-3.0). No telemetry, no cloud.");
        self.clipped_button(c, Rect::new(rc.r - 118.0, rc.t + 14.0, rc.r - 18.0, rc.b - 14.0), &area, "Licenses", Hit::Act(Action::Licenses));
        c.unclip();
        (content_h, view_h)
    }

    // ------------------------------------------------------------------ overlays

    fn draw_bottom(&self, c: &mut Canvas, w: f32, h: f32) {
        let (l, r) = self.content_lr(w);
        let mut bottom = h - 16.0;
        if let Some(stage) = self.paste_stage {
            let rc = Rect::new(l, bottom - 46.0, r, bottom);
            c.fill_round(rc, 8.0, rgba(12, 12, 12, 0.96));
            c.stroke_round(rc, 8.0, rgba(178, 30, 38, 0.8));
            c.fill(Rect::new(rc.l, rc.t + 10.0, rc.l + 3.0, rc.b - 10.0), th::ACCENT);
            let text = match stage {
                Stage::Username => "Riot sign-in ready: click the username field in Riot Client and press Ctrl+V.",
                Stage::Password => "Username pasted. Click the password field and press Ctrl+V.",
            };
            c.text(text, &self.res.f_body, Rect::new(rc.l + 18.0, rc.t, rc.r - 110.0, rc.b), th::TEXT);
            c.button(Rect::new(rc.r - 96.0, rc.t + 8.0, rc.r - 10.0, rc.b - 8.0), "Cancel", Hit::Act(Action::CancelPaste), ButtonKind::Normal);
            bottom -= 56.0;
        }
        if let Some((text, error)) = &self.toast {
            let tw = (self.measure(text, &self.res.f_center) + 40.0).min(r - l);
            let cx = (l + r) / 2.0;
            let rc = Rect::new(cx - tw / 2.0, bottom - 38.0, cx + tw / 2.0, bottom);
            c.fill_round(rc, 8.0, rgba(10, 10, 10, 0.95));
            c.stroke_round(rc, 8.0, if *error { rgba(200, 50, 60, 0.9) } else { th::CARD_BORDER_HOVER });
            c.text(text, &self.res.f_center, rc.inset(12.0, 0.0), th::TEXT);
        }
    }

    fn draw_menu(&self, c: &mut Canvas, m: &Menu, w: f32, h: f32) {
        let item_h = 32.0;
        let mw = 214.0;
        let mh = m.items.len() as f32 * item_h + 12.0;
        let x = m.x.clamp(th::SIDEBAR_W + 4.0, w - mw - 8.0);
        let y = if m.y + mh > h - 8.0 { (m.y - mh - 8.0).max(th::TITLE_H) } else { m.y };
        let rc = Rect::xywh(x, y, mw, mh);
        c.fill_round(Rect::xywh(x + 2.0, y + 4.0, mw, mh), 8.0, rgba(0, 0, 0, 0.35));
        c.fill_round(rc, 8.0, rgba(14, 14, 14, 0.98));
        c.stroke_round(rc, 8.0, th::CARD_BORDER_HOVER);
        c.hit(rc, Hit::Panel);
        for (i, (label, cmd)) in m.items.iter().enumerate() {
            let ir = Rect::xywh(x + 6.0, y + 6.0 + i as f32 * item_h, mw - 12.0, item_h);
            let hit = Hit::Act(Action::MenuItem(i as u8));
            let hv = c.hv(hit);
            if hv > 0.0 {
                c.fill_round(ir, 5.0, if *cmd == MenuCmd::Remove { rgba(178, 30, 38, 0.55 * hv) } else { rgba(255, 255, 255, 0.08 * hv) });
            }
            let col = if *cmd == MenuCmd::Remove { mix(rgba(235, 120, 120, 1.0), th::TEXT, hv) } else { th::TEXT };
            c.text(label, &self.res.f_body, Rect::new(ir.l + 12.0, ir.t, ir.r - 8.0, ir.b), col);
            c.hit(ir, hit);
        }
    }

    fn backdrop(&self, c: &mut Canvas, w: f32, h: f32) {
        let r = Rect::new(0.0, th::TITLE_H - 8.0, w, h);
        c.fill(r, rgba(0, 0, 0, 0.58));
        c.hit(r, Hit::Backdrop);
    }

    fn panel(&self, c: &mut Canvas, rc: Rect) {
        c.fill_round(Rect::xywh(rc.l + 2.0, rc.t + 6.0, rc.w(), rc.h()), 10.0, rgba(0, 0, 0, 0.4));
        c.fill_round(rc, 10.0, rgba(12, 12, 12, 0.985));
        c.stroke_round(rc, 10.0, th::CARD_BORDER_HOVER);
        c.fill(Rect::new(rc.l + 10.0, rc.t, rc.r - 10.0, rc.t + 2.0), rgba(178, 30, 38, 0.9));
        c.hit(rc, Hit::Panel);
    }

    fn draw_modal(&self, c: &mut Canvas, m: &Modal, w: f32, h: f32) {
        if let Modal::Background { draft, dim } = m {
            return self.draw_bg_editor(c, draft, *dim, w, h);
        }
        self.backdrop(c, w, h);
        let pad = 24.0;
        match m {
            Modal::Licenses { scroll } => {
                let pw = (w - 120.0).clamp(300.0, 760.0);
                let ph = (h - 100.0).max(240.0);
                let rc = Rect::xywh((w - pw) / 2.0, (h - ph) / 2.0 + 10.0, pw, ph);
                self.panel(c, rc);
                c.text("About & licenses", &self.res.f_header, Rect::new(rc.l + pad, rc.t + 16.0, rc.r - pad, rc.t + 46.0), th::TEXT);
                let body = Rect::new(rc.l + pad, rc.t + 56.0, rc.r - pad, rc.b - 64.0);
                c.clip(body);
                if let Some((_, layout, _)) = &self.licenses_layout {
                    c.color(th::TEXT_DIM);
                    unsafe { c.dc.DrawTextLayout(v(body.l, body.t - scroll), layout, c.brush, D2D1_DRAW_TEXT_OPTIONS_NONE) };
                }
                c.unclip();
                c.button(Rect::new(rc.r - pad - 96.0, rc.b - 52.0, rc.r - pad, rc.b - 18.0), "Close", Hit::Act(Action::ModalButton(1)), ButtonKind::Normal);
            }
            Modal::Background { .. } => {}
            Modal::Confirm { title, body, ok, danger, .. } => {
                let pw = (w - 80.0).min(440.0);
                let bh = self.wrap_height(body, pw - 2.0 * pad);
                let ph = pad + 30.0 + 10.0 + bh + 24.0 + 36.0 + pad;
                let rc = Rect::xywh((w - pw) / 2.0, (h - ph) / 2.0, pw, ph);
                self.panel(c, rc);
                c.text(title, &self.res.f_header, Rect::new(rc.l + pad, rc.t + pad, rc.r - pad, rc.t + pad + 30.0), th::TEXT);
                self.draw_wrapped(c, body, rc.l + pad, rc.t + pad + 40.0, pw - 2.0 * pad, th::TEXT_DIM);
                self.modal_buttons(c, rc, ok, if *danger { ButtonKind::Danger } else { ButtonKind::Primary });
            }
            Modal::Form { title, note, fields, focus, error, ok, .. } => {
                let pw = (w - 80.0).min(460.0);
                let nh = if note.is_empty() { 0.0 } else { self.wrap_height(note, pw - 2.0 * pad) + 12.0 };
                let fh = fields.len() as f32 * 66.0;
                let eh = if error.is_empty() { 0.0 } else { 26.0 };
                let ph = pad + 30.0 + 10.0 + nh + fh + eh + 12.0 + 36.0 + pad;
                let rc = Rect::xywh((w - pw) / 2.0, (h - ph) / 2.0, pw, ph);
                self.panel(c, rc);
                c.text(title, &self.res.f_header, Rect::new(rc.l + pad, rc.t + pad, rc.r - pad, rc.t + pad + 30.0), th::TEXT);
                let mut y = rc.t + pad + 40.0;
                if !note.is_empty() {
                    self.draw_wrapped(c, note, rc.l + pad, y, pw - 2.0 * pad, th::TEXT_MUTED);
                    y += nh;
                }
                for (i, f) in fields.iter().enumerate() {
                    c.text(f.label, &self.res.f_small, Rect::new(rc.l + pad, y, rc.r - pad, y + 20.0), th::TEXT_DIM);
                    self.draw_field(c, Rect::new(rc.l + pad, y + 22.0, rc.r - pad, y + 58.0), f, i == *focus, Hit::Field(i as u8));
                    y += 66.0;
                }
                if !error.is_empty() {
                    c.text(error, &self.res.f_sub, Rect::new(rc.l + pad, y, rc.r - pad, y + 22.0), rgba(235, 110, 110, 1.0));
                }
                self.modal_buttons(c, rc, ok, ButtonKind::Primary);
            }
        }
    }

    /// Docked to the right so the background behind it shows every change live.
    fn draw_bg_editor(&self, c: &mut Canvas, st: &crate::store::BgStyle, dim: f32, w: f32, h: f32) {
        use crate::store::BgMode;
        // Nothing behind the editor reacts while it is open (no dark backdrop: the window is the preview).
        c.hit(Rect::new(0.0, th::TITLE_H, w, h), Hit::Panel);
        let pad: f32 = 20.0;
        let pw = 340.0f32.min(w - 24.0);
        let ph = (pad + 26.0 + 20.0 + 14.0 + 34.0 + 6.0 * 50.0 + 36.0 + 16.0 + 36.0 + pad).min(h - th::TITLE_H - 16.0);
        let rc = Rect::xywh(w - pw - 16.0, (th::TITLE_H + (h - th::TITLE_H - ph) / 2.0).max(th::TITLE_H + 8.0), pw, ph);
        self.panel(c, rc);
        let (l, r) = (rc.l + pad, rc.r - pad);
        c.text("Adjust background", &self.res.f_header, Rect::new(l, rc.t + pad - 4.0, r, rc.t + pad + 26.0), th::TEXT);
        c.text("Changes show live in the window. Apply keeps them.", &self.res.f_small, Rect::new(l, rc.t + pad + 26.0, r, rc.t + pad + 46.0), th::TEXT_MUTED);
        let mut y = rc.t + pad + 60.0;
        let modes = [("Smart fit", BgMode::Smart), ("Fill", BgMode::Fill), ("Fit", BgMode::Fit), ("Center", BgMode::Center)];
        let cw = (r - l) / modes.len() as f32;
        c.fill_round(Rect::new(l, y, r, y + 34.0), 8.0, rgba(255, 255, 255, 0.06));
        for (i, (label, mode)) in modes.iter().enumerate() {
            let cr = Rect::new(l + cw * i as f32 + 3.0, y + 3.0, l + cw * (i as f32 + 1.0) - 3.0, y + 31.0);
            let hit = Hit::Act(Action::BgMode(i as u8));
            let on = st.mode == *mode;
            if on {
                c.fill_round(cr, 6.0, th::ACCENT);
            } else {
                c.fill_round(cr, 6.0, rgba(255, 255, 255, 0.08 * c.hv(hit)));
            }
            c.text(label, &self.res.f_center_semi, cr, if on { th::TEXT } else { th::TEXT_DIM });
            c.hit(cr, hit);
        }
        y += 34.0 + 14.0;
        let focus = self.bg_focus();
        let pos = st.position.unwrap_or(focus);
        let auto = st.position.is_none();
        let pct = |v: f32| format!("{}%", (v * 100.0).round());
        let sliders: [(&str, f32, String); 6] = [
            ("Zoom", (st.zoom - 1.0) / 2.0, pct(st.zoom)),
            ("Horizontal position", pos.0, if auto { "Auto".into() } else { pct(pos.0) }),
            ("Vertical position", pos.1, if auto { "Auto".into() } else { pct(pos.1) }),
            ("Brightness", st.brightness - 0.5, pct(st.brightness)),
            ("Blur", st.blur / 40.0, format!("{}", st.blur.round())),
            ("Darkness", dim / 0.9, pct(dim)),
        ];
        for (i, (label, t, value)) in sliders.iter().enumerate() {
            c.text(label, &self.res.f_sub, Rect::new(l, y, r - 60.0, y + 20.0), th::TEXT_DIM);
            c.text(value, &self.res.f_sub, Rect::new(r - 60.0, y, r, y + 20.0), th::TEXT);
            let hit = Hit::Act(Action::BgSlider(i as u8));
            let sr = Rect::new(l - 10.0, y + 20.0, r + 10.0, y + 46.0);
            let track = sr.inset(10.0, 0.0);
            let t = t.clamp(0.0, 1.0);
            let hv = c.hv(hit).max(if self.bg_slider == Some(i as u8) { 1.0 } else { 0.0 });
            c.fill_round(Rect::new(track.l, track.cy() - 2.0, track.r, track.cy() + 2.0), 2.0, rgba(255, 255, 255, 0.16));
            c.fill_round(Rect::new(track.l, track.cy() - 2.0, track.l + track.w() * t, track.cy() + 2.0), 2.0, th::ACCENT);
            c.ellipse(track.l + track.w() * t, track.cy(), 7.0 + hv, th::TEXT);
            c.hit(sr, hit);
            y += 50.0;
        }
        let ab = Rect::new(l, y, l + 130.0, y + 32.0);
        c.button(ab, if auto { "Auto position \u{2713}" } else { "Auto position" }, Hit::Act(Action::BgAutoPosition), ButtonKind::Normal);
        c.button(Rect::new(ab.r + 8.0, y, ab.r + 8.0 + 90.0, y + 32.0), "Defaults", Hit::Act(Action::BgDefaults), ButtonKind::Normal);
        let by = rc.b - pad - 36.0;
        let ok = Rect::new(r - 96.0, by, r, by + 36.0);
        c.button(Rect::new(ok.l - 106.0, by, ok.l - 10.0, by + 36.0), "Cancel", Hit::Act(Action::ModalButton(1)), ButtonKind::Normal);
        c.button(ok, "Apply", Hit::Act(Action::ModalButton(0)), ButtonKind::Primary);
    }

    fn modal_buttons(&self, c: &mut Canvas, rc: Rect, ok: &str, kind: ButtonKind) {
        let pad = 24.0;
        let ow = (self.measure(ok, &self.res.f_center_semi) + 36.0).max(96.0);
        let okr = Rect::new(rc.r - pad - ow, rc.b - pad - 36.0, rc.r - pad, rc.b - pad);
        let cancel = Rect::new(okr.l - 10.0 - 96.0, okr.t, okr.l - 10.0, okr.b);
        c.button(cancel, "Cancel", Hit::Act(Action::ModalButton(1)), ButtonKind::Normal);
        c.button(okr, ok, Hit::Act(Action::ModalButton(0)), kind);
    }

    fn draw_busy(&self, c: &mut Canvas, text: &str, w: f32, h: f32) {
        self.backdrop(c, w, h);
        let tw = (self.measure(text, &self.res.f_body) + 64.0).clamp(240.0, w - 80.0);
        let rc = Rect::xywh((w - tw) / 2.0, (h - 64.0) / 2.0, tw, 64.0);
        self.panel(c, rc);
        c.text(text, &self.res.f_body, Rect::new(rc.l + 24.0, rc.t, rc.r - 24.0, rc.b), th::TEXT);
    }
}
