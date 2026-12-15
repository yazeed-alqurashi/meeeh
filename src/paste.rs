//! Riot sequential paste: username on the first Ctrl+V, password on the second, via clipboard
//! *delayed rendering*. No keyboard hook is installed and nothing is typed or logged:
//! Windows asks meeeh for the text only when an application pastes, and meeeh hands it over
//! only if that application is the real Riot Client sign-in window and Ctrl+V is held right now.
//!
//! Guarantees (see tests):
//! * Re-reads during one paste gesture can never advance to the password: the stage advances only
//!   after Ctrl, Shift, V and Insert have all been released (and a short settle time has passed).
//! * A read without a paste gesture (clipboard managers, apps peeking at the clipboard) gets an empty
//!   string and the offer is re-armed; it never advances.
//! * Pasting into any other window cancels; switching away from the Riot window after the first
//!   paste cancels; a timeout cancels; copying something else cancels.
//! * The offer carries Windows' clipboard-history / cloud-sync / monitor exclusion formats.
//! * Rendered secrets are wiped from the clipboard memory before the clipboard is emptied.

use crate::util::{zeroize_u16, Secret};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Username,
    Password,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cancel {
    WrongWindow,
    TargetChanged,
    Timeout,
    ClipboardReplaced,
    User,
    Error,
}

#[derive(Clone, Copy, Debug)]
pub struct RenderCtx {
    pub now_ms: u64,
    pub fg: isize,
    pub fg_is_target: bool,
    pub paste_gesture: bool,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Render {
    Deliver(Stage),
    /// Not a real paste: give an empty string and offer again. Never advances.
    Ignore,
    Cancel(Cancel),
}

#[derive(PartialEq, Eq, Debug)]
pub enum AfterRelease {
    Wait,
    ArmPassword,
    Finish,
}

pub const SETTLE_MS: u64 = 120;

/// Pure state machine (no Win32), fully unit-tested.
#[derive(Debug)]
pub struct Machine {
    stage: Stage,
    awaiting_release: bool,
    delivered_at: u64,
    target: Option<isize>,
    deadline: u64,
    finished: bool,
}

impl Machine {
    pub fn new(now_ms: u64, timeout_ms: u64) -> Self {
        Self { stage: Stage::Username, awaiting_release: false, delivered_at: 0, target: None, deadline: now_ms + timeout_ms, finished: false }
    }
    pub fn stage(&self) -> Stage {
        self.stage
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn finished(&self) -> bool {
        self.finished
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn awaiting_release(&self) -> bool {
        self.awaiting_release
    }

    pub fn on_render(&mut self, c: RenderCtx) -> Render {
        if self.finished {
            return Render::Ignore;
        }
        if c.now_ms >= self.deadline {
            self.finished = true;
            return Render::Cancel(Cancel::Timeout);
        }
        if self.awaiting_release || !c.paste_gesture {
            return Render::Ignore;
        }
        if !c.fg_is_target {
            self.finished = true;
            return Render::Cancel(Cancel::WrongWindow);
        }
        if let Some(t) = self.target {
            if t != c.fg {
                self.finished = true;
                return Render::Cancel(Cancel::TargetChanged);
            }
        }
        self.target = Some(c.fg);
        self.awaiting_release = true;
        self.delivered_at = c.now_ms;
        Render::Deliver(self.stage)
    }

    /// Called while waiting for the paste keys to be released.
    pub fn on_keys(&mut self, now_ms: u64, any_paste_key_down: bool) -> AfterRelease {
        if self.finished || !self.awaiting_release || any_paste_key_down || now_ms < self.delivered_at + SETTLE_MS {
            return AfterRelease::Wait;
        }
        self.awaiting_release = false;
        match self.stage {
            Stage::Username => {
                self.stage = Stage::Password;
                AfterRelease::ArmPassword
            }
            Stage::Password => {
                self.finished = true;
                AfterRelease::Finish
            }
        }
    }

    pub fn on_foreground(&mut self, hwnd: isize) -> Option<Cancel> {
        if self.finished {
            return None;
        }
        match self.target {
            Some(t) if t != hwnd => {
                self.finished = true;
                Some(Cancel::TargetChanged)
            }
            _ => None,
        }
    }

    pub fn on_tick(&mut self, now_ms: u64) -> Option<Cancel> {
        if !self.finished && now_ms >= self.deadline {
            self.finished = true;
            return Some(Cancel::Timeout);
        }
        None
    }
}

// ------------------------------------------------------------------------------------ Win32 driver

pub trait Env {
    /// Ctrl+V or Shift+Insert is being pressed right now.
    fn paste_gesture(&self) -> bool;
    /// Any of Ctrl, Shift, V, Insert is still held.
    fn any_paste_key_down(&self) -> bool;
    /// Foreground window and whether it is the genuine Riot sign-in window.
    fn foreground(&self) -> (isize, bool);
    fn now_ms(&self) -> u64;
}

/// The real environment: key state via GetAsyncKeyState (no hook), Riot window by executable path.
pub struct RealEnv {
    pub client_dir: Option<std::path::PathBuf>,
    start: std::time::Instant,
}

impl RealEnv {
    pub fn new() -> Self {
        // Reset the "pressed since last query" bits so they only reflect presses after arming.
        unsafe {
            for k in [VK_V, VK_INSERT] {
                let _ = GetAsyncKeyState(k.0 as i32);
            }
        }
        Self { client_dir: crate::riot::client_dir(), start: std::time::Instant::now() }
    }
}

fn down(k: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(k.0 as i32) as u16 & 0x8000) != 0 }
}
fn down_or_tapped(k: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(k.0 as i32) as u16 & 0x8001) != 0 }
}

impl Env for RealEnv {
    fn paste_gesture(&self) -> bool {
        (down(VK_CONTROL) && down_or_tapped(VK_V)) || (down(VK_SHIFT) && down_or_tapped(VK_INSERT))
    }
    fn any_paste_key_down(&self) -> bool {
        down(VK_CONTROL) || down(VK_SHIFT) || down(VK_V) || down(VK_INSERT)
    }
    fn foreground(&self) -> (isize, bool) {
        unsafe {
            let h = GetForegroundWindow();
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let ok = match (&self.client_dir, crate::winsys::image_path(pid)) {
                (Some(dir), Some(img)) => crate::riot::is_login_window_exe(&img, dir),
                _ => false,
            };
            (h.0 as isize, ok)
        }
    }
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    Armed(Stage),
    Delivered(Stage),
    Finished,
    Cancelled(Cancel),
}

pub type SecretProvider = Box<dyn Fn(Stage) -> Result<Secret, String>>;
pub type Notify = Box<dyn Fn(Event)>;

const CLASS: PCWSTR = w!("meeeh.clipboard");
const WM_REARM: u32 = WM_APP + 1;
const WM_ASYNC_CANCEL: u32 = WM_APP + 2;
const T_KEYS: usize = 1;
const T_TICK: usize = 2;
const T_RETRY: usize = 3;
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;

struct Active {
    machine: Machine,
    provider: SecretProvider,
    hook: Option<HWINEVENTHOOK>,
    arm_retries: u32,
}

pub struct Controller {
    hwnd: HWND,
    env: Box<dyn Env>,
    notify: Notify,
    active: Option<Active>,
    /// True while a rendered secret (not a delayed offer) sits on the clipboard.
    secret_on_clipboard: bool,
    formats: [u32; 3],
}

thread_local! {
    static CURRENT: RefCell<Option<*mut Controller>> = const { RefCell::new(None) };
    /// Set while meeeh itself empties the clipboard. Windows re-enters our window procedure from
    /// inside EmptyClipboard (WM_DESTROYCLIPBOARD), so this must live outside the `&mut self`
    /// borrow - a plain field write could legally be optimized away across that call.
    static SELF_EMPTYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn empty_clipboard_ourselves() {
    SELF_EMPTYING.with(|f| f.set(true));
    unsafe {
        let _ = EmptyClipboard();
    }
    SELF_EMPTYING.with(|f| f.set(false));
}

fn self_emptying() -> bool {
    SELF_EMPTYING.with(|f| f.get())
}

fn exclusion_formats() -> [u32; 3] {
    unsafe {
        [
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
            RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")),
        ]
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn exclusion_format_ids() -> [u32; 3] {
    exclusion_formats()
}

fn global_from(data: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)).ok()?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return None;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = GlobalUnlock(h);
        Some(h)
    }
}

fn open_clipboard(owner: HWND) -> bool {
    for _ in 0..10 {
        if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    false
}

impl Controller {
    /// Creates the hidden clipboard owner window on the current (UI) thread.
    pub fn new(env: Box<dyn Env>, notify: Notify) -> windows::core::Result<Box<Controller>> {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: CLASS, ..Default::default() };
            RegisterClassW(&wc); // may already exist (tests create several controllers)
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE::default(), CLASS, w!(""), WINDOW_STYLE::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst), None)?;
            let mut c = Box::new(Controller { hwnd, env, notify, active: None, secret_on_clipboard: false, formats: exclusion_formats() });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *c as *mut Controller as isize);
            Ok(c)
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn owner(&self) -> HWND {
        self.hwnd
    }

    /// Starts a session. Any previous session is cancelled first.
    pub fn start(&mut self, provider: SecretProvider, timeout_ms: u64) -> Result<(), String> {
        self.cancel(Cancel::User);
        let now = self.env.now_ms();
        self.active = Some(Active { machine: Machine::new(now, timeout_ms), provider, hook: None, arm_retries: 0 });
        if !self.arm() {
            self.active = None;
            return Err("The clipboard is busy. Try again.".into());
        }
        unsafe {
            SetTimer(Some(self.hwnd), T_TICK, 250, None);
            let hook = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(fg_hook), 0, 0, WINEVENT_OUTOFCONTEXT);
            if let Some(a) = self.active.as_mut() {
                a.hook = (!hook.is_invalid()).then_some(hook);
            }
        }
        CURRENT.with(|c| *c.borrow_mut() = Some(self as *mut Controller));
        Ok(())
    }

    /// Puts a delayed-rendered text offer (plus exclusion formats) on the clipboard.
    fn arm(&mut self) -> bool {
        let Some(stage) = self.active.as_ref().map(|a| a.machine.stage()) else { return false };
        if !open_clipboard(self.hwnd) {
            return false;
        }
        empty_clipboard_ourselves();
        self.secret_on_clipboard = false;
        unsafe {
            let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, None);
            for (i, f) in self.formats.iter().enumerate() {
                let v: u32 = if i == 0 { 1 } else { 0 };
                if let Some(h) = global_from(&v.to_le_bytes()) {
                    if SetClipboardData(*f, Some(HANDLE(h.0))).is_err() {
                        let _ = GlobalFree(Some(h));
                    }
                }
            }
            let _ = CloseClipboard();
        }
        (self.notify)(Event::Armed(stage));
        true
    }

    fn render(&mut self, format: u32) {
        if format != CF_UNICODETEXT.0 as u32 {
            return;
        }
        let Some(active) = self.active.as_mut() else {
            set_text(&[0]);
            return;
        };
        let (fg, is_target) = self.env.foreground();
        let ctx = RenderCtx { now_ms: self.env.now_ms(), fg, fg_is_target: is_target, paste_gesture: self.env.paste_gesture() };
        match active.machine.on_render(ctx) {
            Render::Deliver(stage) => match (active.provider)(stage) {
                Ok(secret) => {
                    let mut text = secret.to_utf16z();
                    set_text(&text);
                    self.secret_on_clipboard = true;
                    zeroize_u16(&mut text);
                    unsafe {
                        SetTimer(Some(self.hwnd), T_KEYS, 25, None);
                    }
                    (self.notify)(Event::Delivered(stage));
                }
                Err(_) => {
                    set_text(&[0]);
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_ASYNC_CANCEL, WPARAM(Cancel::Error as usize), LPARAM(0));
                    }
                }
            },
            Render::Ignore => {
                set_text(&[0]);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_REARM, WPARAM(0), LPARAM(0));
                }
            }
            Render::Cancel(c) => {
                set_text(&[0]);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_ASYNC_CANCEL, WPARAM(c as usize), LPARAM(0));
                }
            }
        }
    }

    fn on_keys_timer(&mut self) {
        let any = self.env.any_paste_key_down();
        let now = self.env.now_ms();
        let Some(a) = self.active.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), T_KEYS);
            }
            return;
        };
        match a.machine.on_keys(now, any) {
            AfterRelease::Wait => {}
            AfterRelease::ArmPassword => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_KEYS);
                }
                if !self.arm() {
                    unsafe {
                        SetTimer(Some(self.hwnd), T_RETRY, 50, None);
                    }
                }
            }
            AfterRelease::Finish => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_KEYS);
                }
                self.wipe_and_clear();
                self.end(Event::Finished);
            }
        }
    }

    /// Wipes our rendered text from clipboard memory, then empties the clipboard (only if we own it).
    fn wipe_and_clear(&mut self) {
        if !open_clipboard(self.hwnd) {
            return;
        }
        unsafe {
            // Only read back text we actually rendered: asking for a still-delayed offer would make
            // Windows ask us (re-entrantly) to render it.
            if GetClipboardOwner().ok() == Some(self.hwnd) && self.secret_on_clipboard {
                if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                    let hg = HGLOBAL(h.0);
                    let p = GlobalLock(hg) as *mut u8;
                    if !p.is_null() {
                        let n = GlobalSize(hg);
                        for i in 0..n {
                            std::ptr::write_volatile(p.add(i), 0);
                        }
                        let _ = GlobalUnlock(hg);
                    }
                }
            }
            if GetClipboardOwner().ok() == Some(self.hwnd) {
                empty_clipboard_ourselves();
            }
            self.secret_on_clipboard = false;
            let _ = CloseClipboard();
        }
    }

    pub fn cancel(&mut self, reason: Cancel) {
        if self.active.is_none() {
            return;
        }
        self.wipe_and_clear();
        self.end(Event::Cancelled(reason));
    }

    fn end(&mut self, ev: Event) {
        if let Some(a) = self.active.take() {
            unsafe {
                if let Some(h) = a.hook {
                    let _ = UnhookWinEvent(h);
                }
                for t in [T_KEYS, T_TICK, T_RETRY] {
                    let _ = KillTimer(Some(self.hwnd), t);
                }
            }
            drop(a);
            CURRENT.with(|c| *c.borrow_mut() = None);
            (self.notify)(ev);
        }
    }

    fn on_foreground(&mut self, hwnd: isize) {
        if let Some(c) = self.active.as_mut().and_then(|a| a.machine.on_foreground(hwnd)) {
            self.cancel(c);
        }
    }

    /// Test hook: simulate a foreground change event.
    #[cfg(test)]
    pub fn simulate_foreground(&mut self, hwnd: isize) {
        self.on_foreground(hwnd);
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel(Cancel::User);
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn set_text(text_z: &[u16]) {
    let bytes = unsafe { std::slice::from_raw_parts(text_z.as_ptr() as *const u8, text_z.len() * 2) };
    if let Some(h) = global_from(bytes) {
        unsafe {
            if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).is_err() {
                let _ = GlobalFree(Some(h));
            }
        }
    }
}

unsafe extern "system" fn fg_hook(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    CURRENT.with(|c| {
        if let Some(p) = *c.borrow() {
            // Safety: the pointer is cleared before the controller ends its session or is dropped.
            unsafe { (*p).on_foreground(hwnd.0 as isize) };
        }
    });
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Controller;
        let Some(c) = p.as_mut() else { return DefWindowProcW(hwnd, msg, wp, lp) };
        match msg {
            WM_RENDERFORMAT => {
                c.render(wp.0 as u32);
                LRESULT(0)
            }
            WM_RENDERALLFORMATS => {
                // We are going away while owning a delayed offer: leave nothing behind.
                if open_clipboard(hwnd) {
                    if GetClipboardOwner().ok() == Some(hwnd) {
                        empty_clipboard_ourselves();
                    }
                    let _ = CloseClipboard();
                }
                LRESULT(0)
            }
            WM_DESTROYCLIPBOARD => {
                if self_emptying() {
                    return LRESULT(0);
                }
                c.secret_on_clipboard = false;
                if c.active.is_some() {
                    // Someone else put something on the clipboard: stop, and do not touch their content.
                    c.end(Event::Cancelled(Cancel::ClipboardReplaced));
                }
                LRESULT(0)
            }
            WM_REARM => {
                if c.active.is_some() && !c.arm() {
                    SetTimer(Some(hwnd), T_RETRY, 50, None);
                }
                LRESULT(0)
            }
            WM_ASYNC_CANCEL => {
                let reason = match wp.0 {
                    x if x == Cancel::WrongWindow as usize => Cancel::WrongWindow,
                    x if x == Cancel::TargetChanged as usize => Cancel::TargetChanged,
                    x if x == Cancel::Timeout as usize => Cancel::Timeout,
                    _ => Cancel::Error,
                };
                c.cancel(reason);
                LRESULT(0)
            }
            WM_TIMER => {
                match wp.0 {
                    T_KEYS => c.on_keys_timer(),
                    T_TICK => {
                        let now = c.env.now_ms();
                        if let Some(r) = c.active.as_mut().and_then(|a| a.machine.on_tick(now)) {
                            c.cancel(r);
                        }
                    }
                    T_RETRY => {
                        let _ = KillTimer(Some(hwnd), T_RETRY);
                        if let Some(a) = c.active.as_mut() {
                            a.arm_retries += 1;
                            if a.arm_retries > 20 {
                                c.cancel(Cancel::Error);
                            } else if !c.arm() {
                                SetTimer(Some(hwnd), T_RETRY, 50, None);
                            }
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Empties the clipboard (Quick Action). Returns false if it could not be opened.
pub fn clear_clipboard() -> bool {
    unsafe {
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                let ok = EmptyClipboard().is_ok();
                let _ = CloseClipboard();
                return ok;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    false
}

#[cfg(test)]
mod machine_tests {
    use super::*;

    fn ctx(now: u64, fg: isize, target: bool, gesture: bool) -> RenderCtx {
        RenderCtx { now_ms: now, fg, fg_is_target: target, paste_gesture: gesture }
    }

    #[test]
    fn happy_path() {
        let mut m = Machine::new(0, 60_000);
        assert_eq!(m.on_render(ctx(10, 7, true, true)), Render::Deliver(Stage::Username));
        assert_eq!(m.on_keys(200, false), AfterRelease::ArmPassword);
        assert_eq!(m.on_render(ctx(400, 7, true, true)), Render::Deliver(Stage::Password));
        assert_eq!(m.on_keys(600, false), AfterRelease::Finish);
        assert!(m.finished());
    }

    #[test]
    fn repeated_requests_in_one_gesture_never_advance() {
        let mut m = Machine::new(0, 60_000);
        assert_eq!(m.on_render(ctx(10, 7, true, true)), Render::Deliver(Stage::Username));
        for t in [11, 12, 20, 50, 100, 300] {
            // keys still held (auto-repeat / multiple reads) -> nothing advances
            assert_eq!(m.on_render(ctx(t, 7, true, true)), Render::Ignore);
            assert_eq!(m.on_keys(t, true), AfterRelease::Wait);
        }
        assert_eq!(m.stage(), Stage::Username);
    }

    #[test]
    fn release_must_settle_before_advancing() {
        let mut m = Machine::new(0, 60_000);
        m.on_render(ctx(1000, 7, true, true));
        assert_eq!(m.on_keys(1000 + SETTLE_MS - 1, false), AfterRelease::Wait);
        assert_eq!(m.stage(), Stage::Username);
        assert_eq!(m.on_keys(1000 + SETTLE_MS, false), AfterRelease::ArmPassword);
    }

    #[test]
    fn reads_without_paste_gesture_are_ignored() {
        let mut m = Machine::new(0, 60_000);
        for t in 0..5 {
            assert_eq!(m.on_render(ctx(t, 7, true, false)), Render::Ignore);
            assert_eq!(m.on_render(ctx(t, 99, false, false)), Render::Ignore, "a clipboard manager peeking must not cancel");
        }
        assert_eq!(m.on_render(ctx(10, 7, true, true)), Render::Deliver(Stage::Username));
    }

    #[test]
    fn paste_into_wrong_window_cancels() {
        let mut m = Machine::new(0, 60_000);
        assert_eq!(m.on_render(ctx(10, 5, false, true)), Render::Cancel(Cancel::WrongWindow));
        assert!(m.finished());
        assert_eq!(m.on_render(ctx(20, 7, true, true)), Render::Ignore);
    }

    #[test]
    fn password_only_to_the_same_window() {
        let mut m = Machine::new(0, 60_000);
        m.on_render(ctx(10, 7, true, true));
        m.on_keys(500, false);
        // Another Riot window (different HWND) asks for the password -> cancel.
        assert_eq!(m.on_render(ctx(600, 8, true, true)), Render::Cancel(Cancel::TargetChanged));
    }

    #[test]
    fn foreground_change_after_first_paste_cancels() {
        let mut m = Machine::new(0, 60_000);
        assert_eq!(m.on_foreground(3), None, "before the first paste, focus may move freely");
        m.on_render(ctx(10, 7, true, true));
        assert_eq!(m.on_foreground(7), None);
        assert_eq!(m.on_foreground(9), Some(Cancel::TargetChanged));
    }

    #[test]
    fn timeout() {
        let mut m = Machine::new(0, 1000);
        assert_eq!(m.on_tick(999), None);
        assert_eq!(m.on_tick(1000), Some(Cancel::Timeout));
        let mut m = Machine::new(0, 1000);
        assert_eq!(m.on_render(ctx(1500, 7, true, true)), Render::Cancel(Cancel::Timeout));
    }
}

#[cfg(test)]
mod clipboard_tests;
