//! Background pictures: fitting (aspect ratio always kept), automatic focus point, readability, and
//! rendering the window-sized picture once (Direct2D effects for blur and brightness) so frames only copy it.

use crate::gfx::Factories;
use crate::store::{BgMode, BgStyle};
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;
use windows_numerics::Matrix3x2;

/// What is known about a picture without keeping it in memory.
#[derive(Clone, Copy, Debug)]
pub struct Analysis {
    pub w: u32,
    pub h: u32,
    /// The most detailed / colourful area, 0..1 on each axis.
    pub focus: (f32, f32),
    /// Average brightness 0..1 (transparent parts count as the black window behind them).
    pub luma: f32,
}

/// Where the picture goes in a window of `w` x `h` pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Picture rectangle: left, top, right, bottom (may extend past the window).
    pub dst: [f32; 4],
    /// Smart mode, very different shape: a blurred copy covers the window behind the picture.
    pub fill: Option<[f32; 4]>,
    /// Window pixels per picture pixel.
    pub k: f32,
}

/// A picture that loses more than half of itself when cropped to the window is shown whole instead.
const SMART_MIN_VISIBLE: f32 = 0.5;
/// Brightest average the background may reach behind the interface (after brightness and darkness).
const MAX_BACKGROUND_LUMA: f32 = 0.32;

pub fn layout(style: &BgStyle, focus: (f32, f32), iw: u32, ih: u32, w: u32, h: u32) -> Layout {
    let (iw, ih, w, h) = (iw.max(1) as f32, ih.max(1) as f32, w.max(1) as f32, h.max(1) as f32);
    let cover = (w / iw).max(h / ih);
    let fit = (w / iw).min(h / ih);
    let (base, letterbox) = match style.mode {
        BgMode::Fill => (cover, false),
        BgMode::Fit => (fit, false),
        BgMode::Center => (1.0, false),
        BgMode::Smart => {
            if fit / cover >= SMART_MIN_VISIBLE {
                (cover, false)
            } else {
                (fit, true)
            }
        }
    };
    let auto = style.position.is_none();
    let (fx, fy) = style.position.unwrap_or(focus);
    let place = |k: f32| {
        let (dw, dh) = (iw * k, ih * k);
        // The chosen point of the picture sits at the same fraction of the window, so it is always visible.
        // Automatic placement centres a picture along a side it does not fill.
        // Along a side the picture overflows, the chosen point moves as close to the middle as the edges
        // allow; along a side it does not fill, it is centred (automatic) or slid between the bars.
        let axis = |win: f32, d: f32, f: f32| {
            if d > win + 0.5 {
                (win / 2.0 - f * d).clamp(win - d, 0.0)
            } else if auto {
                (win - d) / 2.0
            } else {
                (win - d) * f
            }
        };
        let (l, t) = (axis(w, dw, fx), axis(h, dh, fy));
        [l, t, l + dw, t + dh]
    };
    let k = base * style.zoom;
    Layout { dst: place(k), fill: letterbox.then(|| place(cover)), k }
}

/// Extra darkness so text stays readable on bright pictures; never lighter than the user's own setting.
pub fn readable_dim(luma: f32, brightness: f32, dim: f32) -> f32 {
    let l = (luma * brightness).max(0.0);
    let need = if l > MAX_BACKGROUND_LUMA { 1.0 - MAX_BACKGROUND_LUMA / l } else { 0.0 };
    dim.max(need).clamp(0.0, 0.9)
}

fn decoder_frame(f: &Factories, bytes: &[u8]) -> Result<IWICBitmapFrameDecode> {
    unsafe {
        let stream = f.wic.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = f.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        decoder.GetFrame(0)
    }
}

fn scaled_pbgra(f: &Factories, frame: &IWICBitmapFrameDecode, tw: u32, th: u32) -> Result<IWICFormatConverter> {
    unsafe {
        let scaler = f.wic.CreateBitmapScaler()?;
        scaler.Initialize(frame, tw.max(1), th.max(1), WICBitmapInterpolationModeHighQualityCubic)?;
        let conv = f.wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        Ok(conv)
    }
}

/// Size, focus point and brightness, from a small copy of the picture.
pub fn analyze(f: &Factories, bytes: &[u8]) -> Result<Analysis> {
    let frame = decoder_frame(f, bytes)?;
    let (mut w, mut h) = (0u32, 0u32);
    unsafe { frame.GetSize(&mut w, &mut h)? };
    let k = 64.0 / w.max(h).max(1) as f32;
    let (aw, ah) = (((w as f32 * k).round() as u32).max(3), ((h as f32 * k).round() as u32).max(3));
    let conv = scaled_pbgra(f, &frame, aw, ah)?;
    let mut px = vec![0u8; (aw * ah * 4) as usize];
    unsafe { conv.CopyPixels(std::ptr::null(), aw * 4, &mut px)? };
    let (focus, luma) = focus_and_luma(&px, aw as usize, ah as usize);
    Ok(Analysis { w, h, focus, luma })
}

/// Focus = centre of detail (edges) and colour, weighted towards the strongest areas; luma = average.
pub fn focus_and_luma(bgra: &[u8], w: usize, h: usize) -> ((f32, f32), f32) {
    let y: Vec<f32> = bgra.chunks_exact(4).map(|p| (0.0722 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.2126 * p[2] as f32) / 255.0).collect();
    let luma = y.iter().sum::<f32>() / y.len().max(1) as f32;
    let mut energy = Vec::with_capacity(w * h);
    for j in 1..h.saturating_sub(1) {
        for i in 1..w.saturating_sub(1) {
            let gx = y[j * w + i + 1] - y[j * w + i - 1];
            let gy = y[(j + 1) * w + i] - y[(j - 1) * w + i];
            let p = &bgra[(j * w + i) * 4..(j * w + i) * 4 + 3];
            let (mx, mn) = (*p.iter().max().unwrap() as f32, *p.iter().min().unwrap() as f32);
            energy.push((i, j, (gx * gx + gy * gy).sqrt() + 0.25 * (mx - mn) / 255.0));
        }
    }
    // Only what stands out from the picture's typical detail counts (gradients and tints are ignored).
    let mut sorted: Vec<f32> = energy.iter().map(|e| e.2).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
    let (mut sx, mut sy, mut sw) = (0.0f64, 0.0f64, 0.0f64);
    for (i, j, e) in energy {
        let wgt = ((e - median).max(0.0) as f64).powi(2);
        sx += wgt * (i as f64 + 0.5) / w as f64;
        sy += wgt * (j as f64 + 0.5) / h as f64;
        sw += wgt;
    }
    let focus = if sw > 1e-6 { ((sx / sw) as f32, (sy / sw) as f32) } else { (0.5, 0.5) };
    (focus, luma)
}

fn bitmap_props(target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: if target { D2D1_BITMAP_OPTIONS_TARGET } else { D2D1_BITMAP_OPTIONS_NONE },
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}

/// Decodes the picture at `scale` of its size (high-quality cubic), straight onto the device.
pub fn decode(f: &Factories, dc: &ID2D1DeviceContext, bytes: &[u8], a: &Analysis, scale: f32) -> Result<ID2D1Bitmap1> {
    let frame = decoder_frame(f, bytes)?;
    let (tw, th) = ((((a.w as f64 * scale as f64) - 1e-3).ceil() as u32).max(1), (((a.h as f64 * scale as f64) - 1e-3).ceil() as u32).max(1));
    let conv = scaled_pbgra(f, &frame, tw, th)?;
    unsafe { dc.CreateBitmapFromWicBitmap(&conv, Some(&bitmap_props(false))) }
}

fn set_f32(e: &ID2D1Effect, i: u32, v: f32) -> Result<()> {
    unsafe { e.SetValue(i, D2D1_PROPERTY_TYPE_FLOAT, &v.to_le_bytes()) }
}

fn set_enum(e: &ID2D1Effect, i: u32, v: u32) -> Result<()> {
    unsafe { e.SetValue(i, D2D1_PROPERTY_TYPE_ENUM, &v.to_le_bytes()) }
}

fn blur(dc: &ID2D1DeviceContext, input: &ID2D1Image, sigma: f32) -> Result<ID2D1Effect> {
    unsafe {
        let e = dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
        e.SetInput(0, input, true);
        set_f32(&e, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, sigma)?;
        set_enum(&e, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32, D2D1_BORDER_MODE_HARD.0 as u32)?;
        set_enum(&e, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32, D2D1_GAUSSIANBLUR_OPTIMIZATION_QUALITY.0 as u32)?;
        Ok(e)
    }
}

fn brightness(dc: &ID2D1DeviceContext, input: &ID2D1Image, b: f32) -> Result<ID2D1Effect> {
    unsafe {
        let e = dc.CreateEffect(&CLSID_D2D1ColorMatrix)?;
        e.SetInput(0, input, true);
        #[rustfmt::skip]
        let m: [f32; 20] = [b, 0.0, 0.0, 0.0,  0.0, b, 0.0, 0.0,  0.0, 0.0, b, 0.0,  0.0, 0.0, 0.0, 1.0,  0.0, 0.0, 0.0, 0.0];
        let bytes: Vec<u8> = m.iter().flat_map(|v| v.to_le_bytes()).collect();
        e.SetValue(D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32, D2D1_PROPERTY_TYPE_MATRIX_5X4, &bytes)?;
        e.SetValue(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32, D2D1_PROPERTY_TYPE_BOOL, &1u32.to_le_bytes())?;
        Ok(e)
    }
}

/// Draws into a new window-sized bitmap, then puts the device context back the way it was.
fn offscreen(dc: &ID2D1DeviceContext, w: u32, h: u32, draw: impl FnOnce() -> Result<()>) -> Result<ID2D1Bitmap1> {
    unsafe {
        let bmp = dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &bitmap_props(true))?;
        let old = dc.GetTarget().ok();
        let (mut dx, mut dy) = (96.0f32, 96.0f32);
        dc.GetDpi(&mut dx, &mut dy);
        dc.SetTarget(&bmp);
        dc.SetDpi(96.0, 96.0);
        dc.BeginDraw();
        dc.SetTransform(&Matrix3x2::identity());
        dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
        let drawn = draw();
        let ended = dc.EndDraw(None, None);
        dc.SetTransform(&Matrix3x2::identity());
        dc.SetDpi(dx, dy);
        dc.SetTarget(old.as_ref());
        drawn?;
        ended?;
        Ok(bmp)
    }
}

/// The finished background for a `w` x `h` pixel window. `src` is the picture decoded at `src_scale`.
pub fn render(dc: &ID2D1DeviceContext, src: &ID2D1Bitmap1, src_scale: f32, lay: &Layout, style: &BgStyle, px_per_dip: f32, w: u32, h: u32) -> Result<ID2D1Bitmap1> {
    let base = offscreen(dc, w, h, || unsafe {
        if let Some(fr) = lay.fill {
            // Blurred, darker copy behind a picture whose shape is very different from the window.
            let sz = src.GetSize();
            let k = (fr[2] - fr[0]) / sz.width.max(1.0);
            let e = blur(dc, <&ID2D1Image>::from(src), 28.0 * px_per_dip / k.max(1e-3))?;
            dc.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: fr[0], M32: fr[1] });
            dc.DrawImage(&e.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            dc.SetTransform(&Matrix3x2::identity());
            let shade = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.45 }, None)?;
            dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 }, &shade);
        }
        let d = lay.dst;
        let sz = src.GetSize();
        let (dw, dh) = (d[2] - d[0], d[3] - d[1]);
        if (sz.width - dw).abs() < 1.0 && (sz.height - dh).abs() < 1.0 {
            // Decoded at exactly the size shown: copy the pixels 1:1 (keeps the decoder's full quality).
            let (l, t) = ((d[0] + (dw - sz.width) / 2.0).round(), (d[1] + (dh - sz.height) * if d[3] >= h as f32 - 0.5 && d[1] < 0.0 { 1.0 } else { 0.5 }).round());
            dc.DrawBitmap(src, Some(&D2D_RECT_F { left: l, top: t, right: l + sz.width, bottom: t + sz.height }), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
        } else {
            let _ = src_scale;
            dc.DrawBitmap(src, Some(&D2D_RECT_F { left: d[0], top: d[1], right: d[2], bottom: d[3] }), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
        Ok(())
    })?;
    let sigma = style.blur * px_per_dip / 2.0;
    let bright = (style.brightness - 1.0).abs() > 0.005;
    if sigma < 0.25 && !bright {
        return Ok(base);
    }
    offscreen(dc, w, h, || unsafe {
        let mut img: ID2D1Image = <&ID2D1Image>::from(&base).clone();
        let mut keep = Vec::new();
        if sigma >= 0.25 {
            let e = blur(dc, &img, sigma)?;
            img = e.GetOutput()?;
            keep.push(e);
        }
        if bright {
            let e = brightness(dc, &img, style.brightness)?;
            img = e.GetOutput()?;
            keep.push(e);
        }
        dc.DrawImage(&img, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(mode: BgMode) -> BgStyle {
        BgStyle { mode, ..Default::default() }
    }

    const SHAPES: [(u32, u32, &str); 6] =
        [(1920, 1080, "landscape"), (1080, 1920, "portrait"), (2000, 2000, "square"), (5120, 1440, "ultrawide"), (7680, 4320, "8K"), (300, 200, "small")];
    const WINDOWS: [(u32, u32); 4] = [(1100, 600), (1920, 1080), (800, 1000), (3440, 1440)];

    #[test]
    fn never_stretched() {
        for (iw, ih, name) in SHAPES {
            for (w, h) in WINDOWS {
                for mode in [BgMode::Smart, BgMode::Fill, BgMode::Fit, BgMode::Center] {
                    for zoom in [1.0, 1.7, 3.0] {
                        let s = BgStyle { mode, zoom, ..Default::default() };
                        let l = layout(&s, (0.3, 0.7), iw, ih, w, h);
                        let (dw, dh) = (l.dst[2] - l.dst[0], l.dst[3] - l.dst[1]);
                        let rel = (dw / dh) / (iw as f32 / ih as f32);
                        assert!((rel - 1.0).abs() < 1e-4, "{name} {mode:?} in {w}x{h}: aspect changed by {rel}");
                        if let Some(f) = l.fill {
                            let rel = ((f[2] - f[0]) / (f[3] - f[1])) / (iw as f32 / ih as f32);
                            assert!((rel - 1.0).abs() < 1e-4);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn fill_and_smart_leave_no_gaps() {
        for (iw, ih, name) in SHAPES {
            for (w, h) in WINDOWS {
                for (fx, fy) in [(0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (0.2, 0.9)] {
                    for mode in [BgMode::Fill, BgMode::Smart] {
                        let s = BgStyle { mode, position: Some((fx, fy)), ..Default::default() };
                        let l = layout(&s, (0.5, 0.5), iw, ih, w, h);
                        let r = l.fill.unwrap_or(l.dst);
                        let e = 0.01;
                        assert!(r[0] <= e && r[1] <= e && r[2] >= w as f32 - e && r[3] >= h as f32 - e, "{name} {mode:?} {w}x{h} pos {fx},{fy}: {r:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn fit_shows_the_whole_picture() {
        for (iw, ih, name) in SHAPES {
            for (w, h) in WINDOWS {
                let l = layout(&style(BgMode::Fit), (0.5, 0.5), iw, ih, w, h);
                let d = l.dst;
                assert!(d[0] >= -0.01 && d[1] >= -0.01 && d[2] <= w as f32 + 0.01 && d[3] <= h as f32 + 0.01, "{name} {w}x{h}: {d:?}");
                assert!((d[2] - d[0] - w as f32).abs() < 0.01 || (d[3] - d[1] - h as f32).abs() < 0.01, "touches two edges");
            }
        }
    }

    #[test]
    fn center_keeps_native_size() {
        let l = layout(&style(BgMode::Center), (0.5, 0.5), 300, 200, 1100, 600);
        assert_eq!(l.dst, [400.0, 200.0, 700.0, 400.0]);
    }

    #[test]
    fn smart_crops_similar_shapes_and_letterboxes_very_different_ones() {
        let s = style(BgMode::Smart);
        assert!(layout(&s, (0.5, 0.5), 1920, 1080, 1100, 600).fill.is_none(), "landscape fills");
        assert!(layout(&s, (0.5, 0.5), 2000, 2000, 1100, 600).fill.is_none(), "square fills (smart crop)");
        assert!(layout(&s, (0.5, 0.5), 5120, 1440, 1100, 600).fill.is_none(), "ultrawide fills");
        assert!(layout(&s, (0.5, 0.5), 1080, 1920, 1100, 600).fill.is_some(), "portrait shown whole");
    }

    #[test]
    fn focus_point_stays_visible() {
        for (iw, ih, _) in SHAPES {
            for (w, h) in WINDOWS {
                for f in [(0.0, 0.0), (0.13, 0.87), (1.0, 0.5)] {
                    let l = layout(&style(BgMode::Fill), f, iw, ih, w, h);
                    let x = l.dst[0] + (l.dst[2] - l.dst[0]) * f.0;
                    let y = l.dst[1] + (l.dst[3] - l.dst[1]) * f.1;
                    assert!((-0.01..=w as f32 + 0.01).contains(&x) && (-0.01..=h as f32 + 0.01).contains(&y));
                }
            }
        }
    }

    #[test]
    fn focus_finds_the_detailed_area() {
        // 32x32 flat grey picture with a high-contrast checker patch in the lower-right quarter.
        let (w, h) = (32usize, 32usize);
        let mut px = vec![0u8; w * h * 4];
        for j in 0..h {
            for i in 0..w {
                let v = if i >= 20 && j >= 22 && (i + j) % 2 == 0 { 250 } else if i >= 20 && j >= 22 { 10 } else { 120 };
                px[(j * w + i) * 4..(j * w + i) * 4 + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let ((fx, fy), luma) = focus_and_luma(&px, w, h);
        assert!(fx > 0.65 && fy > 0.7, "focus {fx},{fy}");
        assert!((luma - 0.47).abs() < 0.05, "luma {luma}");
    }

    /// Average colour of the middle of a rendered bitmap (copied back from the device).
    fn middle_average(dc: &ID2D1DeviceContext, bmp: &ID2D1Bitmap1, w: u32, h: u32) -> f32 {
        unsafe {
            let mut props = bitmap_props(false);
            props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let cpu = dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, None, 0, &props).unwrap();
            cpu.CopyFromBitmap(None, bmp, None).unwrap();
            let m = cpu.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let mut sum = 0u64;
            let mut n = 0u64;
            for y in h / 4..h * 3 / 4 {
                let row = std::slice::from_raw_parts(m.bits.add((y * m.pitch) as usize), (w * 4) as usize);
                for x in w / 4..w * 3 / 4 {
                    sum += row[(x * 4) as usize] as u64 + row[(x * 4 + 1) as usize] as u64 + row[(x * 4 + 2) as usize] as u64;
                    n += 3;
                }
            }
            cpu.Unmap().unwrap();
            sum as f32 / n as f32
        }
    }

    #[test]
    fn renders_every_mode_and_effect() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let f = Factories::new().unwrap();
        let dc = crate::gfx::Device::probe(&f).unwrap();
        // A plain mid-grey 64x64 PNG made on the fly via WIC is overkill: use the embedded Steam logo on grey.
        let bytes = crate::assets::STEAM_LOGO_PNG;
        let an = analyze(&f, bytes).unwrap();
        let src = decode(&f, &dc, bytes, &an, 0.5).unwrap();
        let (w, h) = (320u32, 200u32);
        let mut results = Vec::new();
        for mode in [BgMode::Smart, BgMode::Fill, BgMode::Fit, BgMode::Center] {
            for (zoom, bright, blur_r) in [(1.0, 1.0, 0.0), (2.0, 1.3, 0.0), (1.0, 0.7, 20.0), (1.0, 1.0, 8.0)] {
                let st = BgStyle { mode, zoom, brightness: bright, blur: blur_r, position: None };
                let lay = layout(&st, an.focus, an.w, an.h, w, h);
                let out = render(&dc, &src, 0.5, &lay, &st, 1.0, w, h).unwrap_or_else(|e| panic!("{mode:?} z{zoom} b{bright} r{blur_r}: {e}"));
                results.push((mode, zoom, bright, blur_r, middle_average(&dc, &out, w, h)));
            }
        }
        let plain: Vec<f32> = results.iter().filter(|r| r.1 == 1.0 && r.2 == 1.0 && r.3 == 0.0).map(|r| r.4).collect();
        assert!(plain.iter().all(|v| *v > 5.0), "plain renders are empty: {results:?}");
        for r in &results {
            assert!(r.4 > 3.0, "{r:?} rendered black");
        }
        let darker = results.iter().find(|r| r.0 == BgMode::Fill && r.2 == 0.7).unwrap().4;
        let base = results.iter().find(|r| r.0 == BgMode::Fill && r.2 == 1.0 && r.3 == 0.0).unwrap().4;
        assert!(darker < base, "brightness 70% should be darker: {darker} vs {base}");
    }

    #[test]
    fn bright_pictures_get_darker_but_never_lighter() {
        assert_eq!(readable_dim(0.2, 1.0, 0.4), 0.4);
        assert_eq!(readable_dim(0.9, 1.0, 0.0), 1.0 - MAX_BACKGROUND_LUMA / 0.9);
        assert!(readable_dim(1.0, 1.5, 0.1) <= 0.9);
        assert!(readable_dim(0.9, 1.0, 0.8) == 0.8);
    }
}
