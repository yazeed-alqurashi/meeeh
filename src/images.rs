//! Avatar and background image handling via WIC (decode, center-crop, scale, encode PNG).

use crate::gfx::Factories;
use crate::util::wide_path;
use std::path::Path;
use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Imaging::*;

fn decode_source(f: &Factories, path: &Path) -> Result<IWICBitmapFrameDecode> {
    let w = wide_path(path);
    unsafe {
        let dec = f.wic.CreateDecoderFromFilename(PCWSTR(w.as_ptr()), None, windows::Win32::Foundation::GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        dec.GetFrame(0)
    }
}

/// Square center-crop scaled to `size` px, as premultiplied BGRA.
fn square(f: &Factories, frame: &IWICBitmapFrameDecode, size: u32) -> Result<IWICBitmapSource> {
    unsafe {
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let side = w.min(h).max(1);
        let clip = f.wic.CreateBitmapClipper()?;
        let rc = WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        clip.Initialize(frame, &rc)?;
        let scaler = f.wic.CreateBitmapScaler()?;
        let target = size.min(side).max(1);
        scaler.Initialize(&clip, target, target, WICBitmapInterpolationModeHighQualityCubic)?;
        let conv = f.wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        conv.cast()
    }
}

/// Decodes an embedded square image (the Steam logo) to `size` px with high-quality scaling, keeping alpha.
pub fn load_embedded(f: &Factories, dc: &ID2D1DeviceContext, bytes: &[u8], size: u32) -> Result<ID2D1Bitmap1> {
    unsafe {
        let stream = f.wic.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let dec = f.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let src = square(f, &frame, size)?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        dc.CreateBitmapFromWicBitmap(&src, Some(&props))
    }
}

/// Makes a window/taskbar icon of `size` px from a picture file (.ico, .png, .jpg ...), keeping transparency.
pub fn load_icon(f: &Factories, path: &Path, size: u32) -> Result<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};
    let frame = decode_source(f, path)?;
    let src = square(f, &frame, size)?;
    unsafe {
        let conv = f.wic.CreateFormatConverter()?;
        conv.Initialize(&src, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
        let (mut w, mut h) = (0u32, 0u32);
        conv.GetSize(&mut w, &mut h)?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        let color = CreateBitmap(w as i32, h as i32, 1, 32, Some(px.as_ptr() as *const _));
        let mask = CreateBitmap(w as i32, h as i32, 1, 1, None);
        let info = ICONINFO { fIcon: true.into(), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// True if WIC can decode the file (used to validate a chosen background).
pub fn is_decodable(f: &Factories, path: &Path) -> bool {
    decode_source(f, path).is_ok()
}
