//! Small always-on-top, click-through, non-activating hint shown while a Riot paste is armed.
//! It never takes focus, so it cannot interfere with the Riot window check.

use crate::util::wide;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("meeeh.indicator");

thread_local! {
    static TEXT: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub struct Indicator {
    hwnd: Option<HWND>,
}

impl Indicator {
    pub fn new() -> Self {
        Self { hwnd: None }
    }

    fn ensure(&mut self) -> Option<HWND> {
        if self.hwnd.is_none() {
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
                let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW).ok()?, ..Default::default() };
                RegisterClassW(&wc);
                let ex = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
                let h = CreateWindowExW(ex, CLASS, w!("meeeh"), WS_POPUP, 0, 0, 10, 10, None, None, Some(hinst), None).ok()?;
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 240, LWA_ALPHA);
                self.hwnd = Some(h);
            }
        }
        self.hwnd
    }

    pub fn show(&mut self, text: &str) {
        let Some(h) = self.ensure() else { return };
        let mut t = wide(text);
        t.pop();
        TEXT.with(|x| *x.borrow_mut() = t);
        unsafe {
            let dpi = GetDpiForWindow(h).max(96) as i32;
            let s = |v: i32| v * dpi / 96;
            let (w, hh) = (s(420), s(54));
            let mon = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let r = mi.rcWork;
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), r.right - w - s(24), r.bottom - hh - s(24), w, hh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(h), None, true);
        }
    }

    pub fn hide(&mut self) {
        if let Some(h) = self.hwnd {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

impl Drop for Indicator {
    fn drop(&mut self) {
        if let Some(h) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                let s = |v: i32| v * dpi / 96;
                let bg = CreateSolidBrush(COLORREF(0x000A0A0A));
                FillRect(hdc, &rc, bg);
                let _ = DeleteObject(bg.into());
                let accent = CreateSolidBrush(COLORREF(0x00261EB2)); // BGR of (178,30,38)
                let bar = RECT { left: 0, top: 0, right: s(4), bottom: rc.bottom };
                FillRect(hdc, &bar, accent);
                let _ = DeleteObject(accent.into());
                let border = CreateSolidBrush(COLORREF(0x00303030));
                let _ = FrameRect(hdc, &rc, border);
                let _ = DeleteObject(border.into());
                let lf = LOGFONTW {
                    lfHeight: -s(14),
                    lfWeight: 600,
                    lfQuality: CLEARTYPE_QUALITY,
                    lfFaceName: {
                        let mut n = [0u16; 32];
                        for (i, c) in "Segoe UI".encode_utf16().enumerate() {
                            n[i] = c;
                        }
                        n
                    },
                    ..Default::default()
                };
                let font = CreateFontIndirectW(&lf);
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00F2F2F2));
                let mut text = TEXT.with(|x| x.borrow().clone());
                if !text.is_empty() {
                    let mut tr = RECT { left: s(18), top: 0, right: rc.right - s(12), bottom: rc.bottom };
                    DrawTextW(hdc, &mut text, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                }
                SelectObject(hdc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
