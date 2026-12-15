//! Notification-area icon (only while "Minimize to tray" is on).

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 40;
pub const CMD_OPEN: u32 = 1;
pub const CMD_EXIT: u32 = 2;

fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    for (i, c) in "meeeh".encode_utf16().enumerate() {
        nid.szTip[i] = c;
    }
    nid
}

pub fn add(hwnd: HWND, icon: HICON) -> bool {
    let mut nid = data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() }
}

pub fn remove(hwnd: HWND) {
    let nid = data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Shows the tray menu; returns the chosen command (0 = none).
pub fn menu(hwnd: HWND) -> u32 {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        let open: Vec<u16> = "Open meeeh\0".encode_utf16().collect();
        let exit: Vec<u16> = "Exit\0".encode_utf16().collect();
        let _ = AppendMenuW(m, MF_STRING, CMD_OPEN as usize, PCWSTR(open.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(m, MF_STRING, CMD_EXIT as usize, PCWSTR(exit.as_ptr()));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(m);
        cmd.0 as u32
    }
}
