//! Colors and metrics (in DIPs) for the approved layout.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}

pub fn mix(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

// Window
pub const DEFAULT_W: f32 = 1100.0;
pub const DEFAULT_H: f32 = 600.0;
pub const MIN_W: f32 = 860.0;
pub const MIN_H: f32 = 480.0;
pub const RESIZE_BORDER: f32 = 6.0;
pub const TITLE_H: f32 = 40.0;
pub const CAPTION_BTN_W: f32 = 46.0;

// Background
pub const BG_TOP_SCRIM: f32 = 0.38; // extra darkening at the top, fading out by mid-height

// Sidebar
pub const SIDEBAR_W: f32 = 184.0;
pub const NAV_TOP: f32 = 112.0;
pub const NAV_ITEM_H: f32 = 44.0;
pub const NAV_ICON_X: f32 = 34.0;
pub const NAV_TEXT_X: f32 = 58.0;
pub const NAV_INDICATOR_W: f32 = 3.0;

// Cards
pub const CONTENT_PAD_L: f32 = 40.0;
pub const CONTENT_PAD_R: f32 = 24.0;
pub const CARDS_TOP: f32 = 112.0;
pub const CARD_H: f32 = 76.0;
pub const CARD_GAP: f32 = 16.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const CARD_ICON: f32 = 34.0;
pub const CARD_ICON_X: f32 = 28.0;
pub const CARD_TEXT_X: f32 = 80.0;

// Animation
pub const HOVER_SECONDS: f32 = 0.12;

// Palette: black & white with restrained dark red.
pub const TEXT: D2D1_COLOR_F = rgba(242, 242, 242, 1.0);
pub const TEXT_DIM: D2D1_COLOR_F = rgba(190, 190, 190, 1.0);
pub const TEXT_MUTED: D2D1_COLOR_F = rgba(150, 150, 150, 1.0);
pub const ACCENT: D2D1_COLOR_F = rgba(178, 30, 38, 1.0);
pub const ACCENT_TINT: D2D1_COLOR_F = rgba(140, 22, 28, 0.30);
pub const SIDEBAR_BG: D2D1_COLOR_F = rgba(6, 6, 6, 0.86);
pub const SIDEBAR_EDGE: D2D1_COLOR_F = rgba(255, 255, 255, 0.06);
pub const CARD_BG: D2D1_COLOR_F = rgba(8, 8, 8, 0.70);
pub const CARD_BG_HOVER: D2D1_COLOR_F = rgba(20, 20, 20, 0.80);
pub const CARD_BORDER: D2D1_COLOR_F = rgba(255, 255, 255, 0.10);
pub const CARD_BORDER_HOVER: D2D1_COLOR_F = rgba(255, 255, 255, 0.24);
pub const CAPTION_HOVER: D2D1_COLOR_F = rgba(255, 255, 255, 0.08);
pub const CLOSE_HOVER: D2D1_COLOR_F = rgba(178, 30, 38, 0.92);
pub const WINDOW_BORDER: D2D1_COLOR_F = rgba(92, 24, 28, 0.95);

pub const STEAM_COLOR: D2D1_COLOR_F = rgba(240, 240, 240, 1.0);
pub const BATTLENET_COLOR: D2D1_COLOR_F = rgba(36, 140, 255, 1.0);
pub const RIOT_COLOR: D2D1_COLOR_F = rgba(214, 48, 58, 1.0);
