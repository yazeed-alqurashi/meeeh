//! Direct3D 11 + Direct2D 1.1 device, flip-model swap chain, and background decoding.

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

/// Device-independent factories, created once per process.
pub struct Factories {
    pub d2d: ID2D1Factory1,
    pub dwrite: IDWriteFactory,
    pub wic: IWICImagingFactory,
}

impl Factories {
    pub fn new() -> Result<Self> {
        unsafe {
            let opts = D2D1_FACTORY_OPTIONS { debugLevel: D2D1_DEBUG_LEVEL_NONE };
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&opts))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self { d2d, dwrite, wic })
        }
    }
}

/// Device-dependent resources. Recreated as a whole if the GPU device is lost.
pub struct Device {
    pub dc: ID2D1DeviceContext,
    pub brush: ID2D1SolidColorBrush,
    swapchain: IDXGISwapChain1,
    _d3d: ID3D11Device,
    target: Option<ID2D1Bitmap1>,
    /// True when rendering with WARP (the default).
    #[allow(dead_code)]
    pub software: bool,
}

fn create_d3d(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
        D3D_FEATURE_LEVEL_9_3,
    ];
    let mut device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    Ok(device.unwrap())
}

impl Device {
    /// Renderer check without a window (used by the update self-test): device, context and a brush.
    pub fn probe(f: &Factories) -> Result<ID2D1DeviceContext> {
        let d3d = create_d3d(D3D_DRIVER_TYPE_WARP).or_else(|_| create_d3d(D3D_DRIVER_TYPE_HARDWARE))?;
        unsafe {
            let dxgi_device: IDXGIDevice = d3d.cast()?;
            let dc = f.d2d.CreateDevice(&dxgi_device)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            Ok(dc)
        }
    }

    pub fn new(f: &Factories, hwnd: HWND, width: u32, height: u32, dpi: f32) -> Result<Self> {
        // WARP (Direct3D's software rasterizer) by default: meeeh only redraws on interaction, and WARP
        // avoids loading the GPU driver (measured: ~2.4x faster start, ~60% less memory, 70 fewer threads)
        // with identical output. MEEEH_RENDERER=gpu selects the hardware device instead.
        let gpu = std::env::var("MEEEH_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("gpu"));
        let order = if gpu { [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] } else { [D3D_DRIVER_TYPE_WARP, D3D_DRIVER_TYPE_HARDWARE] };
        let (d3d, software) = match create_d3d(order[0]) {
            Ok(d) => (d, order[0] == D3D_DRIVER_TYPE_WARP),
            Err(_) => (create_d3d(order[1])?, order[1] == D3D_DRIVER_TYPE_WARP),
        };
        unsafe {
            let dxgi_device: IDXGIDevice = d3d.cast()?;
            let d2d_device = f.d2d.CreateDevice(&dxgi_device)?;
            let dc = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetDpi(dpi, dpi);

            let adapter = dxgi_device.GetAdapter()?;
            let dxgi_factory: IDXGIFactory2 = adapter.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };
            let swapchain = dxgi_factory.CreateSwapChainForHwnd(&d3d, hwnd, &desc, None, None)?;
            let _ = dxgi_factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            let brush = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let mut dev = Self { dc, brush, swapchain, _d3d: d3d, target: None, software };
            dev.bind_target(dpi)?;
            Ok(dev)
        }
    }

    fn bind_target(&mut self, dpi: f32) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swapchain.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                colorContext: std::mem::ManuallyDrop::new(None),
            };
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.dc.SetTarget(&bmp);
            self.target = Some(bmp);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            self.target = None;
            self.swapchain.ResizeBuffers(0, width.max(1), height.max(1), DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            self.dc.SetDpi(dpi, dpi);
        }
        self.bind_target(dpi)
    }

    /// Returns false if the device was lost and must be recreated.
    pub fn present(&self) -> bool {
        let hr = unsafe { self.swapchain.Present(1, DXGI_PRESENT(0)) };
        !(hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET)
    }

}
