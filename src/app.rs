//! Process entry, single instance, window, input, actions and background work.

mod text;
mod view;

use crate::backup;
use crate::battlenet;
use crate::dialogs;
use crate::gfx::{Device, Factories};
use crate::images;
use crate::indicator::Indicator;
use crate::paste::{self, Cancel, Controller, Event as PasteEvent, RealEnv, Stage};
use crate::riot::{self, Vault};
use crate::steam;
use crate::store::{self, Data, LoadOutcome, Platform};
use crate::theme as th;
use crate::tray;
use crate::ui::{Action, Hit, Page, Rect, Res, Toggle};
use crate::util::{data_dir, now_secs};
use crate::winsys;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;
use text::TextField;
use windows::core::{w, Error, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("meeeh.main");
const ANIM_TIMER: usize = 1;
const TOAST_TIMER: usize = 2;
const COPIED_TIMER: usize = 3;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_WORK: u32 = WM_APP + 10;
const WM_PASTE_EVENT: u32 = WM_APP + 11;
const WM_UPDATE: u32 = WM_APP + 12;

/// What the Settings page shows about updates.
#[derive(Clone, PartialEq)]
pub(crate) enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    /// Installed and waiting for a restart.
    Ready(String),
    Failed(String),
}

struct UpdateMsg {
    manual: bool,
    result: std::result::Result<crate::update::Outcome, String>,
}
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub(crate) enum FormKind {
    Rename(Platform, String),
    RiotAdd,
    RiotEdit(String),
    BattleNetAdd,
    BackupPassword,
    RestorePassword(PathBuf),
    CrossAdd,
    CrossEdit(String),
}

pub(crate) enum Pending {
    Switch(Platform, String),
    Remove(Platform, String),
    CloseLaunchers,
    SteamAdd,
    CrossDelete(String),
}

/// One crosshair card: from the built-in library or the user's own.
pub(crate) struct CrossItem {
    pub key: String,
    pub name: String,
    pub sub: String,
    pub code: String,
    pub mine: bool,
}

pub(crate) const CROSS_CATEGORIES: [&str; 5] = ["All", "Favorites", "Pro players", "Community", "My crosshairs"];

pub(crate) enum Modal {
    Confirm { title: String, body: String, ok: String, danger: bool, on_ok: Pending },
    Form { kind: FormKind, title: String, note: String, fields: Vec<TextField>, focus: usize, error: String, ok: String },
    Licenses { scroll: f32 },
    /// Background editor: the window shows `draft` live; Apply saves it, Cancel restores the saved style.
    Background { draft: crate::store::BgStyle, dim: f32 },
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum MenuCmd {
    Switch,
    Rename,
    Favorite,
    Credentials,
    Remove,
    CrossRename,
    CrossEdit,
    CrossDelete,
}

pub(crate) struct Menu {
    pub platform: Platform,
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub items: Vec<(String, MenuCmd)>,
}

pub(crate) struct Drag {
    pub from: usize,
    pub start: (f32, f32),
    pub pos: (f32, f32),
    pub active: bool,
    pub target: usize,
}

enum Work {
    Switched { platform: Platform, id: String, result: std::result::Result<(), String> },
    Done { ok: String, result: std::result::Result<(), String> },
    Restored(std::result::Result<backup::Restored, String>),
}

pub(crate) struct App {
    hwnd: HWND,
    f: Factories,
    dev: Option<Device>,
    res: Res,
    dpi: f32,
    px_w: u32,
    px_h: u32,
    maximized: bool,

    data: Data,
    riot_saved: HashSet<String>,
    steam_dir: Option<PathBuf>,
    active: [Option<String>; 3],
    steam_known_before_add: Option<HashSet<String>>,

    page: Page,
    scroll: HashMap<Page, f32>,
    content_h: f32,
    view_h: f32,
    hits: Vec<(Rect, Hit)>,
    hover: Hit,
    pressed: Hit,
    anim: HashMap<Hit, f32>,
    last_tick: Option<Instant>,
    tracking: bool,
    search: TextField,
    modal: Option<Modal>,
    licenses_layout: Option<(f32, windows::Win32::Graphics::DirectWrite::IDWriteTextLayout, f32)>,
    menu: Option<Menu>,
    toast: Option<(String, bool)>,
    /// The data file as meeeh last read or wrote it. A different file on disk means another program
    /// (restore, migration, a second copy of meeeh) changed it: reload instead of overwriting.
    disk_stamp: store::Stamp,
    /// The data file could not be read at startup: never save over it.
    read_only: bool,
    pub(crate) update_state: UpdateState,
    busy: Option<String>,
    drag: Option<Drag>,
    slider_drag: bool,

    bg_cache: Option<ID2D1Bitmap1>,
    bg_cache_size: (u32, u32),
    /// What the cached background was made for (window size and style); a different key rebuilds it.
    bg_key: Option<(u32, u32, crate::store::BgStyle)>,
    /// Size, focus and brightness of the current picture (outer None = not analysed yet, inner = no picture).
    bg_an: Option<Option<crate::background::Analysis>>,
    /// The picture decoded on the device, and its scale; kept across resizes.
    bg_bmp: Option<(ID2D1Bitmap1, f32)>,
    /// Which point of the picture stays in place while the window is being resized.
    bg_anchor: (f32, f32),
    /// The background editor slider being dragged.
    bg_slider: Option<u8>,
    in_sizemove: bool,
    steam_logo: Option<(ID2D1Bitmap1, u32)>,
    /// Riot Games page tab (0 = Accounts, the default; 1 = Crosshairs) and crosshair category.
    pub(crate) riot_tab: u8,
    pub(crate) cross_cat: u8,
    /// The card that just copied its code ("Copied!" for a moment).
    pub(crate) cross_copied: Option<String>,
    /// Crosshair previews on the device, by code.
    pub(crate) cross_bitmaps: HashMap<String, ID2D1Bitmap1>,

    paste: Option<Box<Controller>>,
    paste_account: Option<String>,
    paste_stage: Option<Stage>,
    indicator: Indicator,
    tray_icon: bool,
    icon: HICON,
    /// The icons built into the EXE (big, small), used when there is no custom icon.
    builtin_icons: (HICON, HICON),
    /// A custom icon loaded from the data folder (big, small); destroyed when replaced.
    custom_icons: Option<(HICON, HICON)>,
    taskbar_created: u32,
}

pub fn fatal(e: &Error) {
    let msg: Vec<u16> = format!("meeeh could not start.\n\n{}\0", e.message()).encode_utf16().collect();
    unsafe {
        MessageBoxW(None, PCWSTR(msg.as_ptr()), w!("meeeh"), MB_OK | MB_ICONERROR);
    }
}

pub fn run() -> Result<()> {
    let background_start = std::env::args().any(|a| a.eq_ignore_ascii_case("--background"));
    unsafe {
        // Single instance per data folder: bring the existing window forward instead of starting a second
        // copy. A separate data folder (MEEEH_DATA_DIR, used for testing) gets its own instance, so tests
        // never touch the real data or the user's open window.
        let mut name = String::from("Local\\meeeh.single-instance");
        if std::env::var_os("MEEEH_DATA_DIR").is_some() {
            let dir = data_dir().to_string_lossy().to_lowercase();
            let hash = dir.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
            name.push_str(&format!(".{hash:016x}"));
        }
        let name_w = crate::util::wide(&name);
        let _mutex = CreateMutexW(None, true, PCWSTR(name_w.as_ptr()))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(CLASS, None) {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return Ok(());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;

        let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
        // Pick the exact sizes from the .ico (crisp title bar, taskbar and Alt+Tab) instead of scaling one.
        let load = |metric_x, metric_y| -> HICON {
            LoadImageW(Some(hinst), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(metric_x), GetSystemMetrics(metric_y), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default()
        };
        let icon = load(SM_CXICON, SM_CYICON);
        let icon_small = load(SM_CXSMICON, SM_CYSMICON);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hIcon: icon,
            hIconSm: icon_small,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }

        let (data, outcome) = store::load();
        let f = Factories::new()?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            w!("meeeh"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(hinst),
            None,
        )?;

        // Size (remembered, in DIPs) and centre on the monitor the window landed on.
        let dpi = GetDpiForWindow(hwnd) as f32;
        let s = dpi / 96.0;
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let work = mi.rcWork;
        let want_w = if data.settings.window_w >= th::MIN_W as u32 { data.settings.window_w as f32 } else { th::DEFAULT_W };
        let want_h = if data.settings.window_h >= th::MIN_H as u32 { data.settings.window_h as f32 } else { th::DEFAULT_H };
        let ww = ((want_w * s) as i32).min(work.right - work.left);
        let wh = ((want_h * s) as i32).min(work.bottom - work.top);
        let x = work.left + (work.right - work.left - ww) / 2;
        let y = work.top + (work.bottom - work.top - wh) / 2;
        SetWindowPos(hwnd, None, x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED)?;

        // DWM keeps drawing the drop shadow for the frameless window.
        let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);

        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc)?;
        let (pw, ph) = ((rc.right - rc.left) as u32, (rc.bottom - rc.top) as u32);
        let dev = Device::new(&f, hwnd, pw, ph, dpi)?;
        let res = Res::new(&f)?;
        let mut app = Box::new(App {
            hwnd,
            f,
            dev: Some(dev),
            res,
            dpi,
            px_w: pw,
            px_h: ph,
            maximized: false,
            data,
            riot_saved: HashSet::new(),
            steam_dir: steam::install_dir(),
            active: [None, None, None],
            steam_known_before_add: None,
            page: Page::Home,
            scroll: HashMap::new(),
            riot_tab: 0,
            cross_cat: 0,
            cross_copied: None,
            cross_bitmaps: HashMap::new(),
            content_h: 0.0,
            view_h: 0.0,
            hits: Vec::new(),
            hover: Hit::None,
            pressed: Hit::None,
            anim: HashMap::new(),
            last_tick: None,
            tracking: false,
            search: TextField::new("Search", false).placeholder("Search"),
            modal: None,
            licenses_layout: None,
            menu: None,
            toast: None,
            disk_stamp: store::stamp(),
            read_only: matches!(outcome, LoadOutcome::Unreadable) || store::redirected_to().is_some(),
            update_state: UpdateState::Idle,
            busy: None,
            drag: None,
            slider_drag: false,
            bg_cache: None,
            bg_cache_size: (0, 0),
            bg_key: None,
            bg_an: None,
            bg_bmp: None,
            bg_anchor: (0.5, 1.0),
            bg_slider: None,
            in_sizemove: false,
            steam_logo: None,
            paste: None,
            paste_account: None,
            paste_stage: None,
            indicator: Indicator::new(),
            tray_icon: false,
            icon: icon_small,
            builtin_icons: (icon, icon_small),
            custom_icons: None,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        });
        app.load_background();
        app.apply_icon();
        app.detect_all();
        app.sync_tray();
        if crate::update::cleanup_after_update() {
            app.toast(&format!("meeeh was updated to {}.", crate::update::VERSION), false);
        }
        if crate::update::configured() && app.data.settings.auto_update && !app.read_only {
            app.check_updates(false);
        }
        if app.data.settings.start_with_windows {
            app.write_autostart(true); // keeps the path current if the EXE was moved
        }
        match outcome {
            LoadOutcome::Recovered(_) => app.toast("Your data file was damaged. The last good copy was restored.", true),
            _ if store::redirected_to().is_some() => app.toast(
                "meeeh was started by another app that gives it a private copy of your data, so your saved accounts are not shown and nothing will be saved. Start meeeh from its own shortcut or File Explorer.",
                true,
            ),
            LoadOutcome::Unreadable => app.toast("Your saved accounts could not be read. Changes will not be saved until meeeh is restarted.", true),
            LoadOutcome::Fresh | LoadOutcome::Loaded => {}
        }
        let maximize = app.data.settings.window_maximized;
        let start_hidden = background_start && app.data.settings.minimize_to_tray;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(app) as isize);

        if start_hidden {
            // Started with Windows in tray mode: stay in the notification area.
        } else if background_start {
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        } else {
            // No splash: cloak, render the first frame, then reveal - so the window never flashes white.
            let cloak: i32 = 1;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &cloak as *const _ as _, 4);
            let _ = ShowWindow(hwnd, if maximize { SW_SHOWMAXIMIZED } else { SW_SHOW });
            if let Some(app) = app_mut(hwnd) {
                app.render();
            }
            let uncloak: i32 = 0;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &uncloak as *const _ as _, 4);
            let _ = SetForegroundWindow(hwnd);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        CoUninitialize();
    }
    Ok(())
}

unsafe fn app_mut<'a>(hwnd: HWND) -> Option<&'a mut App> {
    let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    p.as_mut()
}

fn lparam_point(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// Days since 1970-01-01 to (year, month, day), UTC.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

impl App {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }
    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ------------------------------------------------------------------ data helpers

    fn save(&mut self) {
        if self.read_only {
            return;
        }
        if self.reload_if_changed_on_disk() {
            return; // reload re-ran detection, which saved on top of the newer file
        }
        match store::save(&self.data) {
            Ok(()) => self.disk_stamp = store::stamp(),
            Err(e) => self.toast(&format!("Could not save: {e}"), true),
        }
    }

    /// If another program replaced the data file since meeeh last read or wrote it, load that file
    /// (it is newer) and re-detect, instead of overwriting it with what is in memory. Returns true if reloaded.
    fn reload_if_changed_on_disk(&mut self) -> bool {
        let now = store::stamp();
        if now.is_none() || now == self.disk_stamp {
            return false;
        }
        let (data, outcome) = store::load();
        if !matches!(outcome, LoadOutcome::Loaded) {
            return false;
        }
        // Keep window and appearance settings that only live in memory consistent with the new file.
        self.data = data;
        self.disk_stamp = now;
        self.load_background();
        self.detect_all();
        self.invalidate();
        true
    }

    /// Runs the update check on a background thread; the UI never waits for the network.
    fn check_updates(&mut self, manual: bool) {
        if self.update_state == UpdateState::Checking || matches!(self.update_state, UpdateState::Ready(_)) {
            return;
        }
        self.update_state = UpdateState::Checking;
        let skip = if manual { None } else { self.data.settings.update_skip.clone() };
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            if !manual {
                std::thread::sleep(std::time::Duration::from_secs(4)); // let startup finish first
            }
            let msg = Box::new(UpdateMsg { manual, result: crate::update::run(skip.as_deref()) });
            unsafe {
                let p = Box::into_raw(msg);
                if PostMessageW(Some(HWND(hwnd as *mut _)), WM_UPDATE, WPARAM(0), LPARAM(p as isize)).is_err() {
                    drop(Box::from_raw(p));
                }
            }
        });
        self.invalidate();
    }

    fn on_update(&mut self, m: UpdateMsg) {
        use crate::update::Outcome;
        self.update_state = match m.result {
            Ok(Outcome::NotConfigured) | Ok(Outcome::Skipped(_)) => UpdateState::Idle,
            Ok(Outcome::UpToDate) => {
                if m.manual {
                    self.toast(&format!("meeeh {} is up to date.", crate::update::VERSION), false);
                }
                UpdateState::UpToDate
            }
            Ok(Outcome::Installed(v)) => {
                self.data.settings.update_skip = None;
                self.save();
                self.toast(&format!("meeeh {v} is installed. It starts next time, or use Restart in Settings."), false);
                UpdateState::Ready(v)
            }
            Ok(Outcome::RolledBack(v, why)) => {
                self.data.settings.update_skip = Some(v);
                self.save();
                self.toast(&why, true);
                UpdateState::Failed(why)
            }
            Err(e) => {
                if m.manual {
                    self.toast(&e, true);
                }
                UpdateState::Failed(e)
            }
        };
        self.invalidate();
    }

    fn toast(&mut self, text: &str, error: bool) {
        self.toast = Some((text.to_string(), error));
        unsafe {
            SetTimer(Some(self.hwnd), TOAST_TIMER, if error { 6000 } else { 3500 }, None);
        }
        self.invalidate();
    }

    fn detect(&mut self, p: Platform) {
        let before = self.data.platform(p).clone();
        match p {
            Platform::Steam => {
                if let Some(dir) = self.steam_dir.clone() {
                    let users = steam::read_login_users(&dir);
                    if let Some(known) = self.steam_known_before_add.as_ref() {
                        // Accounts that appeared after "Add" are wanted even if they were removed before.
                        let new: Vec<String> = users.iter().filter(|u| !known.contains(&u.steam_id)).map(|u| u.steam_id.clone()).collect();
                        for id in new {
                            self.data.steam.unignore(&id);
                        }
                    }
                    for u in &users {
                        if !self.data.steam.is_ignored(&u.steam_id) {
                            self.data.steam.upsert_detected(&u.steam_id, &u.account_name, &u.persona_name);
                        }
                    }
                    self.active[0] = steam::active_account(&users);
                }
            }
            Platform::BattleNet => {
                for e in battlenet::read_saved() {
                    let id = e.to_ascii_lowercase();
                    if battlenet::looks_like_email(&e) && !self.data.battlenet.is_ignored(&id) {
                        self.data.battlenet.upsert_detected(&id, &e, "");
                    }
                }
                self.active[1] = battlenet::active_account().map(|e| e.to_ascii_lowercase());
            }
            Platform::Riot => {
                self.riot_saved = Vault::load().ids().into_iter().collect();
            }
        }
        if *self.data.platform(p) != before {
            self.save();
        }
    }

    fn detect_all(&mut self) {
        for p in Platform::ALL {
            self.detect(p);
        }
    }

    pub(crate) fn display_name(&self, p: Platform, idx: usize, pos: usize) -> String {
        let a = &self.data.platform(p).accounts[idx];
        let n = a.display_name();
        if self.data.settings.streamer_mode && a.custom_name.is_none() && (n == a.login || n.contains('@')) {
            return format!("Account {}", pos + 1);
        }
        n.to_string()
    }

    /// Indices into the platform's accounts in display order, filtered by the search text.
    pub(crate) fn visible(&self, p: Platform) -> Vec<usize> {
        let pd = self.data.platform(p);
        let q = self.search.text().trim().to_lowercase();
        let order = pd.display_order();
        if q.is_empty() {
            return order;
        }
        order
            .into_iter()
            .enumerate()
            .filter(|(pos, i)| {
                let a = &pd.accounts[*i];
                let name = self.display_name(p, *i, *pos).to_lowercase();
                name.contains(&q) || (!self.data.settings.streamer_mode && (a.login.to_lowercase().contains(&q) || a.auto_name.to_lowercase().contains(&q)))
            })
            .map(|(_, i)| i)
            .collect()
    }

    fn account_name(&self, p: Platform, id: &str) -> String {
        let pd = self.data.platform(p);
        let order = pd.display_order();
        order
            .iter()
            .position(|&i| pd.accounts[i].id.eq_ignore_ascii_case(id))
            .map(|pos| self.display_name(p, order[pos], pos))
            .unwrap_or_else(|| "account".into())
    }

    // ------------------------------------------------------------------ background

    /// The picture bytes: the user's own background, else the embedded artwork (personal builds).
    pub(crate) fn background_bytes(&self) -> Option<std::borrow::Cow<'static, [u8]>> {
        if let Some(n) = &self.data.settings.custom_background {
            if let Ok(b) = std::fs::read(data_dir().join(n)) {
                return Some(std::borrow::Cow::Owned(b));
            }
        }
        crate::assets::BACKGROUND_PNG.map(std::borrow::Cow::Borrowed)
    }

    fn load_background(&mut self) {
        self.drop_bg_all();
        self.bg_an = None;
        self.invalidate();
    }

    /// Forgets the window-sized background (rebuilt from the decoded picture on the next frame).
    fn drop_bg(&mut self) {
        self.bg_cache = None;
        self.bg_cache_size = (0, 0);
        self.bg_key = None;
    }

    /// Also frees the decoded picture (hidden window, new device).
    fn drop_bg_all(&mut self) {
        self.drop_bg();
        self.bg_bmp = None;
    }

    /// The style shown right now: the editor's draft while it is open, else the saved one.
    pub(crate) fn bg_style_now(&self) -> (crate::store::BgStyle, f32) {
        if let Some(Modal::Background { draft, dim }) = &self.modal {
            return (*draft, *dim);
        }
        (self.data.settings.background_style, self.data.settings.background_dim)
    }

    /// The automatic focus point: the built-in artwork keeps its bottom edge, other pictures their detail.
    pub(crate) fn bg_focus(&self) -> (f32, f32) {
        match self.bg_an {
            Some(Some(a)) if self.data.settings.custom_background.is_some() => a.focus,
            _ if self.data.settings.custom_background.is_none() => (0.5, 1.0),
            _ => (0.5, 0.5),
        }
    }

    fn set_bg_slider(&mut self, i: u8, x: f32) {
        let Some((r, _)) = self.hits.iter().rev().find(|(_, h)| *h == Hit::Act(Action::BgSlider(i))).copied() else { return };
        let track = r.inset(10.0, 0.0);
        let t = ((x - track.l) / track.w().max(1.0)).clamp(0.0, 1.0);
        let focus = self.bg_focus();
        if let Some(Modal::Background { draft, dim }) = self.modal.as_mut() {
            let pos = draft.position.unwrap_or(focus);
            match i {
                0 => draft.zoom = ((1.0 + t * 2.0) * 100.0).round() / 100.0,
                1 => draft.position = Some(((t * 100.0).round() / 100.0, pos.1)),
                2 => draft.position = Some((pos.0, (t * 100.0).round() / 100.0)),
                3 => draft.brightness = ((0.5 + t) * 100.0).round() / 100.0,
                4 => draft.blur = (t * 40.0).round(),
                _ => *dim = (t * 0.9 * 100.0).round() / 100.0,
            }
            *draft = draft.sanitized();
            self.invalidate();
        }
    }

    // ------------------------------------------------------------------ rendering & animation

    fn render(&mut self) {
        if self.px_w == 0 || self.px_h == 0 {
            return;
        }
        if self.dev.is_none() {
            match Device::new(&self.f, self.hwnd, self.px_w, self.px_h, self.dpi) {
                Ok(d) => self.dev = Some(d),
                Err(_) => return,
            }
            self.steam_logo = None;
            self.cross_bitmaps.clear();
            self.licenses_layout = None;
            self.load_background();
        }
        let ok = self.draw_frame();
        if !ok {
            // Device lost (driver update, GPU reset): rebuild everything on the next paint.
            self.dev = None;
            self.drop_bg_all();
            self.steam_logo = None;
            self.cross_bitmaps.clear();
            self.invalidate();
        }
    }

    fn set_hover(&mut self, h: Hit) {
        if self.hover != h {
            self.hover = h;
            self.start_anim();
        }
    }

    fn start_anim(&mut self) {
        if self.last_tick.is_none() {
            self.last_tick = Some(Instant::now());
            unsafe {
                SetTimer(Some(self.hwnd), ANIM_TIMER, 15, None);
            }
        }
        self.invalidate();
    }

    fn step_anim(&mut self, dt: f32) -> bool {
        let k = dt / th::HOVER_SECONDS;
        if self.hover != Hit::None {
            self.anim.entry(self.hover).or_insert(0.0);
        }
        let mut moving = false;
        let hover = self.hover;
        self.anim.retain(|h, v| {
            let target = if *h == hover { 1.0 } else { 0.0 };
            if *v < target {
                *v = (*v + k).min(1.0);
            } else if *v > target {
                *v = (*v - k).max(0.0);
            }
            if *v != target {
                moving = true;
            }
            !(*v == 0.0 && target == 0.0)
        });
        moving
    }

    fn on_anim_timer(&mut self) {
        let now = Instant::now();
        let dt = self.last_tick.map(|t| (now - t).as_secs_f32()).unwrap_or(0.016).min(0.05);
        self.last_tick = Some(now);
        let moving = self.step_anim(dt);
        self.render();
        unsafe {
            let _ = ValidateRect(Some(self.hwnd), None);
        }
        if !moving {
            // Animation finished: stop the timer so idle CPU returns to zero.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER);
            }
            self.last_tick = None;
        }
    }

    fn hit_at(&self, x: i32, y: i32) -> Hit {
        let s = self.scale();
        let (x, y) = (x as f32 / s, y as f32 / s);
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h).unwrap_or(Hit::None)
    }

    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        let s = self.scale();
        (x as f32 / s, y as f32 / s)
    }

    // ------------------------------------------------------------------ window state

    fn hide_to_tray(&mut self) {
        self.sync_tray();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.drop_bg_all();
    }

    fn show_window(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    /// Uses the user's own icon from the data folder if set (kept across updates), else the built-in one.
    fn apply_icon(&mut self) {
        let custom = self.data.settings.custom_icon.as_ref().and_then(|name| {
            let path = data_dir().join(name);
            let (big, small) = unsafe { (GetSystemMetrics(SM_CXICON) as u32, GetSystemMetrics(SM_CXSMICON) as u32) };
            let b = images::load_icon(&self.f, &path, big).ok()?;
            let s = images::load_icon(&self.f, &path, small).ok()?;
            Some((b, s))
        });
        let (big, small) = custom.unwrap_or(self.builtin_icons);
        unsafe {
            SendMessageW(self.hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(big.0 as isize)));
            SendMessageW(self.hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(small.0 as isize)));
        }
        self.icon = small;
        if let Some((b, s)) = std::mem::replace(&mut self.custom_icons, custom) {
            unsafe {
                let _ = DestroyIcon(b);
                let _ = DestroyIcon(s);
            }
        }
        if self.tray_icon {
            tray::remove(self.hwnd);
            self.tray_icon = tray::add(self.hwnd, self.icon);
        }
    }

    fn sync_tray(&mut self) {
        let want = self.data.settings.minimize_to_tray;
        if want && !self.tray_icon {
            self.tray_icon = tray::add(self.hwnd, self.icon);
        } else if !want && self.tray_icon {
            tray::remove(self.hwnd);
            self.tray_icon = false;
        }
    }

    fn request_close(&mut self) {
        if self.data.settings.minimize_to_tray {
            self.hide_to_tray();
        } else {
            self.exit();
        }
    }

    fn exit(&mut self) {
        if self.busy.is_some() {
            self.show_window();
            self.toast("Please wait until the current switch finishes.", false);
            return;
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn remember_window(&mut self) {
        unsafe {
            let zoomed = IsZoomed(self.hwnd).as_bool();
            let iconic = IsIconic(self.hwnd).as_bool();
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(self.hwnd, &mut wp).is_ok() {
                let r = wp.rcNormalPosition;
                let s = self.scale();
                self.data.settings.window_w = (((r.right - r.left) as f32) / s).round() as u32;
                self.data.settings.window_h = (((r.bottom - r.top) as f32) / s).round() as u32;
            }
            if !iconic {
                self.data.settings.window_maximized = zoomed;
            }
        }
    }

    fn write_autostart(&mut self, on: bool) {
        if on {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            if winsys::reg_set_string(HKEY_CURRENT_USER, RUN_KEY, "meeeh", &format!("\"{exe}\" --background")).is_err() {
                self.toast("Could not enable start with Windows.", true);
            }
        } else {
            winsys::reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, "meeeh");
        }
    }

    // ------------------------------------------------------------------ background work

    fn spawn<F: FnOnce() -> Work + Send + 'static>(&mut self, busy: &str, f: F) {
        self.busy = Some(busy.to_string());
        self.menu = None;
        let hwnd = self.hwnd.0 as isize;
        std::thread::spawn(move || {
            let w = Box::new(f());
            unsafe {
                let p = Box::into_raw(w);
                if PostMessageW(Some(HWND(hwnd as _)), WM_WORK, WPARAM(0), LPARAM(p as isize)).is_err() {
                    drop(Box::from_raw(p));
                }
            }
        });
        self.invalidate();
    }

    fn on_work(&mut self, w: Work) {
        self.busy = None;
        match w {
            Work::Switched { platform, id, result } => match result {
                Ok(()) => {
                    self.data.platform_mut(platform).mark_used(&id);
                    self.save();
                    self.detect(platform);
                    let name = self.account_name(platform, &id);
                    self.toast(&format!("Switched to {name}."), false);
                    if self.data.settings.close_after_switch {
                        self.request_close();
                    }
                }
                Err(e) => {
                    self.detect(platform);
                    self.toast(&e, true);
                }
            },
            Work::Done { ok, result } => {
                match result {
                    Ok(()) => self.toast(&ok, false),
                    Err(e) => self.toast(&e, true),
                }
                self.detect_all();
            }
            Work::Restored(r) => match r {
                Ok(r) => {
                    let keep_tray = self.data.settings.minimize_to_tray;
                    self.data = r.data;
                    self.load_background();
                    self.sync_tray();
                    let sw = self.data.settings.start_with_windows;
                    self.write_autostart(sw);
                    let _ = keep_tray;
                    self.detect_all();
                    let n = self.data.steam.accounts.len() + self.data.battlenet.accounts.len() + self.data.riot.accounts.len();
                    self.toast(&format!("Backup restored: {n} accounts ({} with Riot credentials).", r.riot_count), false);
                }
                Err(e) => self.toast(&e, true),
            },
        }
        self.invalidate();
    }

    // ------------------------------------------------------------------ switching

    fn switch_to(&mut self, p: Platform, id: String, confirmed: bool) {
        if self.busy.is_some() {
            return;
        }
        let Some(acc) = self.data.platform(p).find(&id).cloned() else { return };
        let name = self.account_name(p, &id);
        match p {
            Platform::Steam => {
                let Some(dir) = self.steam_dir.clone() else { return self.toast("Steam is not installed.", true) };
                if acc.login.is_empty() {
                    return self.toast("Steam no longer remembers this account. Use Add and sign in to it once.", true);
                }
                if !confirmed && steam::running_game() != 0 {
                    return self.confirm(
                        "A Steam game is running",
                        "Switching restarts Steam, which closes the running game. Unsaved progress may be lost.",
                        "Close game and switch",
                        true,
                        Pending::Switch(p, id),
                    );
                }
                let login = acc.login.clone();
                self.spawn(&format!("Switching Steam to {name}\u{2026}"), move || Work::Switched { platform: p, result: steam::switch(&dir, &id, &login, true), id });
            }
            Platform::BattleNet => {
                if !confirmed {
                    if let Some(game) = battlenet::running_game() {
                        return self.confirm(
                            &format!("{game} is running"),
                            "Switching restarts Battle.net, which closes the running game. Unsaved progress may be lost.",
                            "Close game and switch",
                            true,
                            Pending::Switch(p, id),
                        );
                    }
                }
                let email = acc.login.clone();
                self.spawn(&format!("Switching Battle.net to {name}\u{2026}"), move || Work::Switched { platform: p, result: battlenet::switch(&email, true), id });
            }
            Platform::Riot => {
                if !self.riot_saved.contains(&id) {
                    return self.open_riot_form(Some(id));
                }
                self.start_riot_paste(id);
            }
        }
    }

    fn start_riot_paste(&mut self, id: String) {
        if riot::client_exe().is_none() {
            return self.toast("Riot Client is not installed.", true);
        }
        self.end_paste_session();
        if !winsys::is_running(&riot::CLIENT_PROCESSES) {
            if let Err(e) = riot::start_client() {
                return self.toast(&e, true);
            }
        }
        let hwnd = self.hwnd.0 as isize;
        let notify: paste::Notify = Box::new(move |ev| {
            let code: usize = match ev {
                PasteEvent::Armed(Stage::Username) => 1,
                PasteEvent::Armed(Stage::Password) => 2,
                PasteEvent::Delivered(_) => 3,
                PasteEvent::Finished => 4,
                PasteEvent::Cancelled(c) => 10 + c as usize,
            };
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_PASTE_EVENT, WPARAM(code), LPARAM(0));
            }
        });
        let mut ctl = match Controller::new(Box::new(RealEnv::new()), notify) {
            Ok(c) => c,
            Err(_) => return self.toast("Could not prepare the clipboard.", true),
        };
        let vid = id.clone();
        let provider: paste::SecretProvider = Box::new(move |stage| {
            let v = Vault::load();
            match stage {
                Stage::Username => v.username(&vid),
                Stage::Password => v.password(&vid),
            }
        });
        if let Err(e) = ctl.start(provider, paste::DEFAULT_TIMEOUT_MS) {
            return self.toast(&e, true);
        }
        self.paste = Some(ctl);
        self.paste_account = Some(id);
        self.invalidate();
    }

    fn end_paste_session(&mut self) {
        if let Some(mut c) = self.paste.take() {
            c.cancel(Cancel::User);
        }
        self.paste_account = None;
        self.paste_stage = None;
        self.indicator.hide();
    }

    fn on_paste_event(&mut self, code: usize) {
        match code {
            1 | 2 => {
                let stage = if code == 1 { Stage::Username } else { Stage::Password };
                self.paste_stage = Some(stage);
                let name = self.paste_account.clone().map(|id| self.account_name(Platform::Riot, &id)).unwrap_or_default();
                let text = if code == 1 {
                    format!("meeeh \u{00B7} {name}: click the Riot username field, press Ctrl+V")
                } else {
                    "meeeh \u{00B7} Now click the Riot password field, press Ctrl+V".to_string()
                };
                self.indicator.show(&text);
            }
            3 => {}
            4 => {
                if let Some(id) = self.paste_account.clone() {
                    self.data.riot.mark_used(&id);
                    self.save();
                }
                self.paste = None;
                self.paste_account = None;
                self.paste_stage = None;
                self.indicator.hide();
                self.toast("Sign-in details pasted. Clipboard cleared.", false);
                if self.data.settings.close_after_switch {
                    self.request_close();
                }
            }
            c if c >= 10 => {
                self.paste = None;
                self.paste_account = None;
                self.paste_stage = None;
                self.indicator.hide();
                let msg = match c - 10 {
                    x if x == Cancel::WrongWindow as usize => "Paste cancelled: that window is not the Riot Client sign-in.",
                    x if x == Cancel::TargetChanged as usize => "Paste cancelled: you switched away from the Riot Client.",
                    x if x == Cancel::Timeout as usize => "Paste cancelled: it timed out. Clipboard cleared.",
                    x if x == Cancel::ClipboardReplaced as usize => "Paste cancelled: something else was copied.",
                    x if x == Cancel::User as usize => "Paste cancelled. Clipboard cleared.",
                    _ => "Paste cancelled because of a clipboard error.",
                };
                self.toast(msg, c - 10 != Cancel::User as usize);
            }
            _ => {}
        }
        self.invalidate();
    }

    // ------------------------------------------------------------------ modals

    fn confirm(&mut self, title: &str, body: &str, ok: &str, danger: bool, on_ok: Pending) {
        self.menu = None;
        self.modal = Some(Modal::Confirm { title: title.into(), body: body.into(), ok: ok.into(), danger, on_ok });
        self.invalidate();
    }

    fn form(&mut self, kind: FormKind, title: &str, note: &str, ok: &str, fields: Vec<TextField>) {
        self.menu = None;
        self.modal = Some(Modal::Form { kind, title: title.into(), note: note.into(), fields, focus: 0, error: String::new(), ok: ok.into() });
        self.invalidate();
    }

    fn open_riot_form(&mut self, id: Option<String>) {
        let streamer = self.data.settings.streamer_mode;
        match id {
            None => self.form(
                FormKind::RiotAdd,
                "Add Riot account",
                "The username and password are encrypted with Windows (DPAPI) and only pasted into the Riot Client sign-in window.",
                "Save",
                vec![
                    TextField::new("Display name", false).placeholder("Optional"),
                    TextField::new("Riot username", streamer),
                    TextField::new("Password", true),
                ],
            ),
            Some(id) => {
                let name = self.data.riot.find(&id).and_then(|a| a.custom_name.clone()).unwrap_or_default();
                let mut user = String::new();
                if let Ok(u) = Vault::load().username(&id) {
                    user = String::from_utf8_lossy(u.bytes()).into_owned();
                }
                let fields = vec![
                    TextField::new("Display name", false).placeholder("Optional").with_text(&name),
                    TextField::new("Riot username", streamer).with_text(&user),
                    TextField::new("Password", true).placeholder(if self.riot_saved.contains(&id) { "Leave empty to keep the saved password" } else { "" }),
                ];
                unsafe { crate::util::zeroize(user.as_bytes_mut()) };
                self.form(FormKind::RiotEdit(id), "Riot sign-in details", "Stored encrypted on this PC only.", "Save", fields);
            }
        }
    }

    fn modal_button(&mut self, i: u8) {
        let Some(m) = self.modal.take() else { return };
        if i == 1 {
            self.licenses_layout = None;
            self.invalidate();
            return; // Cancel / Close
        }
        match m {
            Modal::Confirm { on_ok, .. } => self.run_pending(on_ok),
            Modal::Licenses { .. } => self.licenses_layout = None,
            Modal::Background { draft, dim } => {
                self.data.settings.background_style = draft;
                self.data.settings.background_dim = dim;
                self.save();
            }
            Modal::Form { kind, title, note, fields, focus, ok, .. } => {
                if let Err(error) = self.submit_form(&kind, &fields) {
                    self.modal = Some(Modal::Form { kind, title, note, fields, focus, error, ok });
                }
            }
        }
        self.invalidate();
    }

    fn run_pending(&mut self, p: Pending) {
        match p {
            Pending::Switch(pl, id) => self.switch_to(pl, id, true),
            Pending::Remove(pl, id) => {
                if let Some(a) = self.data.platform_mut(pl).find(&id).cloned() {
                    if let Some(img) = &a.custom_image {
                        let _ = std::fs::remove_file(store::avatars_dir().join(img));
                    }
                    if pl == Platform::Riot {
                        self.data.riot.remove(&id);
                        let mut v = Vault::load();
                        v.remove(&id);
                        if let Err(e) = v.save() {
                            self.toast(&e, true);
                        }
                        self.riot_saved.remove(&id);
                    } else {
                        self.data.platform_mut(pl).remove_and_ignore(&id);
                    }
                    self.save();
                    self.toast("Removed from meeeh.", false);
                }
            }
            Pending::CloseLaunchers => {
                let dir = self.steam_dir.clone();
                self.spawn("Closing launchers\u{2026}", move || {
                    let mut errs = Vec::new();
                    if let Some(d) = dir {
                        if let Err(e) = steam::close(&d) {
                            errs.push(e);
                        }
                    }
                    if let Err(e) = battlenet::close() {
                        errs.push(e);
                    }
                    if let Err(e) = riot::close_client() {
                        errs.push(e);
                    }
                    Work::Done { ok: "Launchers closed.".into(), result: if errs.is_empty() { Ok(()) } else { Err(errs.join(" ")) } }
                });
            }
            Pending::CrossDelete(id) => {
                self.data.crosshairs.custom.retain(|c| c.id != id);
                let key = format!("my:{id}");
                self.data.crosshairs.favorites.retain(|f| *f != key);
                self.save();
            }
            Pending::SteamAdd => {
                let Some(dir) = self.steam_dir.clone() else { return };
                self.steam_known_before_add = Some(steam::read_login_users(&dir).into_iter().map(|u| u.steam_id).collect());
                self.spawn("Opening Steam sign-in\u{2026}", move || Work::Done {
                    ok: "Sign in to the new account in Steam. It appears here automatically.".into(),
                    result: steam::begin_add_account(&dir),
                });
            }
        }
    }

    fn submit_form(&mut self, kind: &FormKind, fields: &[TextField]) -> std::result::Result<(), String> {
        match kind {
            FormKind::CrossAdd | FormKind::CrossEdit(_) => {
                let name = fields[0].text().trim().to_string();
                let code = fields[1].text().trim().to_string();
                if name.is_empty() {
                    return Err("Enter a name.".into());
                }
                if name.chars().count() > 40 {
                    return Err("Use a shorter name (40 characters at most).".into());
                }
                crate::crosshair::parse(&code)?;
                match kind {
                    FormKind::CrossEdit(id) => {
                        if let Some(c) = self.data.crosshairs.custom.iter_mut().find(|c| c.id == *id) {
                            c.name = name;
                            c.code = code;
                        }
                    }
                    _ => {
                        let id = crate::crypto::random_id();
                        self.data.crosshairs.custom.insert(0, crate::store::CustomCrosshair { id, name, code });
                    }
                }
                self.save();
            }
            FormKind::Rename(p, id) => {
                let name = fields[0].text().trim().to_string();
                if let Some(a) = self.data.platform_mut(*p).find_mut(id) {
                    a.custom_name = (!name.is_empty()).then_some(name);
                }
                self.save();
            }
            FormKind::RiotAdd | FormKind::RiotEdit(_) => {
                let name = fields[0].text().trim().to_string();
                let user = fields[1].secret();
                let pass = fields[2].secret();
                if user.is_empty() {
                    return Err("Enter the Riot username.".into());
                }
                let mut vault = Vault::load();
                let id = match kind {
                    FormKind::RiotEdit(id) => id.clone(),
                    _ => crate::crypto::random_id(),
                };
                if pass.is_empty() {
                    if !vault.contains(&id) {
                        return Err("Enter the password.".into());
                    }
                    vault.set_username(&id, &user)?;
                } else {
                    vault.set(&id, &user, &pass)?;
                }
                vault.save()?;
                self.riot_saved.insert(id.clone());
                if self.data.riot.find(&id).is_none() {
                    self.data.riot.upsert_detected(&id, "", "");
                }
                if let Some(a) = self.data.riot.find_mut(&id) {
                    a.custom_name = (!name.is_empty()).then_some(name);
                    if a.custom_name.is_none() {
                        a.auto_name = "Riot account".into();
                    }
                }
                self.save();
                self.toast("Riot account saved (encrypted).", false);
            }
            FormKind::BattleNetAdd => {
                let email = fields[0].text().trim().to_string();
                if !battlenet::looks_like_email(&email) {
                    return Err("Enter the email address of the Battle.net account.".into());
                }
                let id = email.to_ascii_lowercase();
                if self.data.battlenet.find(&id).is_some() {
                    return Err("This account is already in meeeh.".into());
                }
                self.data.battlenet.unignore(&id);
                self.data.battlenet.upsert_detected(&id, &email, "");
                let name = fields[1].text().trim().to_string();
                if let Some(a) = self.data.battlenet.find_mut(&id) {
                    a.custom_name = (!name.is_empty()).then_some(name);
                }
                self.save();
                self.toast("Added. Switch to it to sign in with Battle.net.", false);
            }
            FormKind::BackupPassword => {
                let pw = fields[0].secret();
                let pw2 = fields[1].secret();
                if pw.bytes().len() < 8 {
                    return Err("Use at least 8 characters.".into());
                }
                if pw.bytes() != pw2.bytes() {
                    return Err("The passwords do not match.".into());
                }
                let days = (now_secs() / 86_400) as i64;
                let (y, m, d) = civil(days);
                let name = format!("meeeh-backup-{y:04}{m:02}{d:02}.meeehbak");
                let Some(out) = dialogs::save_file(self.hwnd, "Save meeeh backup", &name, "meeehbak", &[("meeeh backup", "*.meeehbak")]) else { return Ok(()) };
                let snap = backup::Snapshot { data: self.data.clone(), vault: Vault::load() };
                self.spawn("Encrypting backup\u{2026}", move || Work::Done { ok: "Backup saved.".into(), result: backup::create(snap, pw, &out) });
            }
            FormKind::RestorePassword(path) => {
                let pw = fields[0].secret();
                if pw.is_empty() {
                    return Err("Enter the backup password.".into());
                }
                self.end_paste_session();
                let path = path.clone();
                let keep = self.data.settings.clone();
                self.spawn("Restoring backup\u{2026}", move || Work::Restored(backup::restore(&path, pw, &keep)));
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ menus

    fn open_menu(&mut self, p: Platform, idx: usize, x: f32, y: f32) {
        let a = &self.data.platform(p).accounts[idx];
        let mut items = vec![("Switch".to_string(), MenuCmd::Switch), ("Rename".to_string(), MenuCmd::Rename)];
        items.push((if a.favorite { "Remove from favorites" } else { "Add to favorites" }.into(), MenuCmd::Favorite));
        if p == Platform::Riot {
            items.push(("Edit sign-in details".into(), MenuCmd::Credentials));
        }
        items.push(("Remove from meeeh".into(), MenuCmd::Remove));
        self.menu = Some(Menu { platform: p, id: a.id.clone(), x, y, items });
        self.invalidate();
    }

    // ------------------------------------------------------------------ crosshairs

    /// The crosshair cards for the current category and search: the user's own first, then the library.
    pub(crate) fn cross_items(&self) -> Vec<CrossItem> {
        let cx = &self.data.crosshairs;
        let q = self.search.text().trim().to_lowercase();
        let mut v: Vec<CrossItem> = Vec::new();
        for c in &cx.custom {
            v.push(CrossItem { key: format!("my:{}", c.id), name: c.name.clone(), sub: "Your crosshair".into(), code: c.code.clone(), mine: true });
        }
        for p in crate::crosshair::LIBRARY {
            let sub = match p.kind {
                crate::crosshair::Kind::Pro if !p.team.is_empty() => format!("Pro player \u{00B7} {}", p.team),
                crate::crosshair::Kind::Pro => "Pro player".into(),
                crate::crosshair::Kind::Community => "Community preset".into(),
            };
            v.push(CrossItem { key: format!("lib:{}", p.name), name: p.name.into(), sub, code: p.code.into(), mine: false });
        }
        let lib_kind = |k: &str| crate::crosshair::LIBRARY.iter().find(|p| format!("lib:{}", p.name) == k).map(|p| p.kind);
        v.retain(|it| {
            let in_cat = match self.cross_cat {
                1 => cx.favorites.contains(&it.key),
                2 => lib_kind(&it.key) == Some(crate::crosshair::Kind::Pro),
                3 => lib_kind(&it.key) == Some(crate::crosshair::Kind::Community),
                4 => it.mine,
                _ => true,
            };
            in_cat && (q.is_empty() || it.name.to_lowercase().contains(&q) || it.sub.to_lowercase().contains(&q))
        });
        v
    }

    fn cross_form(&mut self, id: Option<String>) {
        let cur = id.as_ref().and_then(|id| self.data.crosshairs.custom.iter().find(|c| c.id == *id)).cloned().unwrap_or_default();
        let name = TextField::new("Name", false).with_text(&cur.name).placeholder("For example: My Vandal crosshair");
        let code = TextField::new("Crosshair code", false).with_text(&cur.code).placeholder("0;P;c;5;h;0;0l;4;0o;2;0a;1;1b;0");
        let note = "Paste a code from VALORANT (Settings \u{2192} Crosshair \u{2192} Export Profile Code). meeeh draws the preview from it.";
        match id {
            Some(id) => self.form(FormKind::CrossEdit(id), "Edit crosshair", note, "Save", vec![name, code]),
            None => self.form(FormKind::CrossAdd, "Add a crosshair", note, "Add", vec![name, code]),
        }
    }

    fn open_cross_menu(&mut self, k: u16, x: f32, y: f32) {
        let Some(it) = self.cross_items().into_iter().nth(k as usize).filter(|it| it.mine) else { return };
        let id = it.key.trim_start_matches("my:").to_string();
        let items = vec![("Rename".to_string(), MenuCmd::CrossRename), ("Edit code".to_string(), MenuCmd::CrossEdit), ("Delete".to_string(), MenuCmd::CrossDelete)];
        self.menu = Some(Menu { platform: Platform::Riot, id, x, y, items });
        self.invalidate();
    }

    fn menu_command(&mut self, i: u8) {
        let Some(m) = self.menu.take() else { return };
        let Some((_, cmd)) = m.items.get(i as usize).cloned() else { return };
        let (p, id) = (m.platform, m.id);
        match cmd {
            MenuCmd::CrossRename | MenuCmd::CrossEdit => {
                self.cross_form(Some(id));
                if let (MenuCmd::CrossEdit, Some(Modal::Form { focus, .. })) = (cmd, self.modal.as_mut()) {
                    *focus = 1;
                }
                return self.invalidate();
            }
            MenuCmd::CrossDelete => {
                let name = self.data.crosshairs.custom.iter().find(|c| c.id == id).map(|c| c.name.clone()).unwrap_or_default();
                self.confirm(&format!("Delete {name}?"), "This removes your crosshair from meeeh. Nothing changes in VALORANT.", "Delete", true, Pending::CrossDelete(id));
                return self.invalidate();
            }
            _ => {}
        }
        let name = self.account_name(p, &id);
        match cmd {
            MenuCmd::Switch => self.switch_to(p, id, false),
            MenuCmd::Rename => {
                let cur = self.data.platform(p).find(&id).and_then(|a| a.custom_name.clone()).unwrap_or_else(|| name.clone());
                let mut f = TextField::new("Name", false).with_text(&cur).placeholder("Leave empty for the automatic name");
                f.select_all();
                self.form(FormKind::Rename(p, id), "Rename account", "", "Save", vec![f]);
            }
            MenuCmd::Favorite => self.toggle_favorite(p, &id),
            MenuCmd::Credentials => self.open_riot_form(Some(id)),
            MenuCmd::CrossRename | MenuCmd::CrossEdit | MenuCmd::CrossDelete => {}
            MenuCmd::Remove => {
                let body = if p == Platform::Riot {
                    "This removes the account and its encrypted sign-in details from meeeh on this PC. Your Riot account itself is not affected."
                } else {
                    "This only removes it from meeeh. The account and the launcher's saved sign-in are not touched."
                };
                self.confirm(&format!("Remove {name}?"), body, "Remove", true, Pending::Remove(p, id));
            }
        }
        self.invalidate();
    }

    fn toggle_favorite(&mut self, p: Platform, id: &str) {
        if let Some(a) = self.data.platform_mut(p).find_mut(id) {
            a.favorite = !a.favorite;
        }
        self.save();
        self.invalidate();
    }

    // ------------------------------------------------------------------ actions

    fn activate(&mut self, h: Hit) {
        if self.busy.is_some() && !matches!(h, Hit::Minimize | Hit::Maximize | Hit::Close) {
            return;
        }
        match h {
            Hit::Minimize => unsafe {
                if self.data.settings.minimize_to_tray {
                    self.hide_to_tray();
                } else {
                    let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                }
            },
            Hit::Maximize => unsafe {
                let cmd = if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = ShowWindow(self.hwnd, cmd);
            },
            Hit::Close => self.request_close(),
            Hit::Nav(i) => {
                self.page = [Page::Home, Page::QuickActions, Page::Settings][i as usize % 3];
                if self.page == Page::QuickActions {
                    self.detect_all();
                }
            }
            Hit::Row(k) => {
                if let Page::Platform(p) = self.page {
                    if let Some(&idx) = self.visible(p).get(k as usize) {
                        let id = self.data.platform(p).accounts[idx].id.clone();
                        self.switch_to(p, id, false);
                    }
                }
            }
            Hit::Star(k) => {
                if let Page::Platform(p) = self.page {
                    if let Some(&idx) = self.visible(p).get(k as usize) {
                        let id = self.data.platform(p).accounts[idx].id.clone();
                        self.toggle_favorite(p, &id);
                    }
                }
            }
            Hit::More(k) => {
                if let Page::Platform(p) = self.page {
                    if let Some(&idx) = self.visible(p).get(k as usize) {
                        let r = self.hits.iter().rev().find(|(_, hh)| *hh == h).map(|(r, _)| *r).unwrap_or_default();
                        self.open_menu(p, idx, r.r - 200.0, r.b + 4.0);
                    }
                }
            }
            Hit::Cross(k) => {
                if let Some(it) = self.cross_items().into_iter().nth(k as usize) {
                    if crate::crosshair::copy_text(self.hwnd, &it.code) {
                        self.cross_copied = Some(it.key);
                        unsafe {
                            SetTimer(Some(self.hwnd), COPIED_TIMER, 1300, None);
                        }
                    } else {
                        self.toast("Could not copy: another program is using the clipboard.", true);
                    }
                }
            }
            Hit::CrossStar(k) => {
                if let Some(it) = self.cross_items().into_iter().nth(k as usize) {
                    let favs = &mut self.data.crosshairs.favorites;
                    if let Some(i) = favs.iter().position(|f| *f == it.key) {
                        favs.remove(i);
                    } else {
                        favs.push(it.key);
                    }
                    self.save();
                }
            }
            Hit::CrossMore(k) => {
                let r = self.hits.iter().rev().find(|(_, hh)| *hh == h).map(|(r, _)| *r).unwrap_or_default();
                self.open_cross_menu(k, r.r - 200.0, r.b + 4.0);
            }
            Hit::Backdrop => {
                self.menu = None;
            }
            Hit::Act(a) => self.action(a),
            _ => {}
        }
        self.invalidate();
    }

    fn action(&mut self, a: Action) {
        match a {
            Action::OpenPlatform(p) => {
                self.page = Page::Platform(p);
                self.riot_tab = 0;
                self.search.clear();
                self.detect(p);
            }
            Action::Back => {
                self.page = Page::Home;
                self.search.clear();
            }
            Action::RiotTab(t) => {
                if self.riot_tab != t {
                    self.riot_tab = t;
                    self.search.clear();
                    self.scroll.remove(&self.page);
                }
            }
            Action::CrossCategory(i) => {
                self.cross_cat = i;
                self.scroll.remove(&self.page);
            }
            Action::Add if self.page == Page::Platform(Platform::Riot) && self.riot_tab == 1 => self.cross_form(None),
            Action::Add => {
                let Page::Platform(p) = self.page else { return };
                match p {
                    Platform::Steam => {
                        if self.steam_dir.is_none() {
                            return self.toast("Steam is not installed.", true);
                        }
                        let game = steam::running_game() != 0;
                        self.confirm(
                            "Add a Steam account",
                            if game {
                                "A game is running. Steam restarts to its sign-in screen, which closes the game. Sign in to the new account and it appears here automatically."
                            } else {
                                "Steam restarts to its sign-in screen. Sign in to the new account and it appears here automatically. Your other saved accounts are kept."
                            },
                            if game { "Close game and continue" } else { "Continue" },
                            game,
                            Pending::SteamAdd,
                        );
                    }
                    Platform::BattleNet => self.form(
                        FormKind::BattleNetAdd,
                        "Add Battle.net account",
                        "Accounts you sign in to in Battle.net are also added automatically.",
                        "Add",
                        vec![TextField::new("Email", self.data.settings.streamer_mode), TextField::new("Display name", false).placeholder("Optional")],
                    ),
                    Platform::Riot => self.open_riot_form(None),
                }
            }
            Action::Toggle(t) => {
                let s = &mut self.data.settings;
                match t {
                    Toggle::StartWithWindows => {
                        s.start_with_windows = !s.start_with_windows;
                        let on = s.start_with_windows;
                        self.write_autostart(on);
                    }
                    Toggle::Tray => {
                        s.minimize_to_tray = !s.minimize_to_tray;
                        self.sync_tray();
                    }
                    Toggle::CloseAfterSwitch => s.close_after_switch = !s.close_after_switch,
                    Toggle::Streamer => s.streamer_mode = !s.streamer_mode,
                    Toggle::AutoUpdate => s.auto_update = !s.auto_update,
                }
                self.save();
            }
            Action::DimSlider | Action::BgSlider(_) => {}
            Action::AdjustBackground => {
                let s = &self.data.settings;
                self.modal = Some(Modal::Background { draft: s.background_style, dim: s.background_dim });
            }
            Action::BgMode(i) => {
                if let Some(Modal::Background { draft, .. }) = self.modal.as_mut() {
                    draft.mode = match i {
                        1 => crate::store::BgMode::Fill,
                        2 => crate::store::BgMode::Fit,
                        3 => crate::store::BgMode::Center,
                        _ => crate::store::BgMode::Smart,
                    };
                }
            }
            Action::BgAutoPosition => {
                if let Some(Modal::Background { draft, .. }) = self.modal.as_mut() {
                    draft.position = None;
                }
            }
            Action::BgDefaults => {
                if let Some(Modal::Background { draft, dim }) = self.modal.as_mut() {
                    *draft = crate::store::BgStyle::default();
                    *dim = crate::store::Settings::default().background_dim;
                }
            }
            Action::ChangeBackground => {
                if let Some(src) = dialogs::open_file(self.hwnd, "Choose a background", &[("Images", "*.png;*.jpg;*.jpeg;*.bmp;*.webp"), ("All files", "*.*")]) {
                    if !images::is_decodable(&self.f, &src) {
                        return self.toast("That file is not a supported picture.", true);
                    }
                    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
                    let name = format!("background-{}.{ext}", crate::crypto::random_id());
                    let _ = std::fs::create_dir_all(data_dir());
                    match std::fs::copy(&src, data_dir().join(&name)) {
                        Ok(_) => {
                            if let Some(old) = self.data.settings.custom_background.replace(name) {
                                let _ = std::fs::remove_file(data_dir().join(old));
                            }
                            self.save();
                            self.load_background();
                        }
                        Err(_) => self.toast("Could not copy the picture.", true),
                    }
                }
            }
            Action::ChangeIcon => {
                if let Some(src) = dialogs::open_file(self.hwnd, "Choose an app icon", &[("Icons and images", "*.ico;*.png;*.jpg;*.jpeg;*.bmp;*.webp"), ("All files", "*.*")]) {
                    if images::load_icon(&self.f, &src, 32).is_err() {
                        self.toast("That file is not a supported picture.", true);
                    } else {
                        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
                        let name = format!("icon-{}.{ext}", crate::crypto::random_id());
                        match std::fs::create_dir_all(data_dir()).and_then(|_| std::fs::copy(&src, data_dir().join(&name))) {
                            Ok(_) => {
                                if let Some(old) = self.data.settings.custom_icon.replace(name) {
                                    let _ = std::fs::remove_file(data_dir().join(old));
                                }
                                self.save();
                                self.apply_icon();
                            }
                            Err(e) => self.toast(&format!("Could not copy the icon: {e}"), true),
                        }
                    }
                }
            }
            Action::ResetIcon => {
                if let Some(old) = self.data.settings.custom_icon.take() {
                    let _ = std::fs::remove_file(data_dir().join(old));
                }
                self.save();
                self.apply_icon();
            }
            Action::ResetBackground => {
                if let Some(old) = self.data.settings.custom_background.take() {
                    let _ = std::fs::remove_file(data_dir().join(old));
                }
                self.save();
                self.load_background();
            }
            Action::Backup => self.form(
                FormKind::BackupPassword,
                "Back up meeeh",
                "Accounts, names, pictures, settings and Riot sign-in details are encrypted with this password (AES-256). It cannot be recovered if you forget it.",
                "Choose file\u{2026}",
                vec![TextField::new("Backup password", true), TextField::new("Repeat password", true)],
            ),
            Action::Restore => {
                if let Some(path) = dialogs::open_file(self.hwnd, "Restore meeeh backup", &[("meeeh backup", "*.meeehbak"), ("All files", "*.*")]) {
                    self.form(
                        FormKind::RestorePassword(path),
                        "Restore backup",
                        "This replaces meeeh's accounts and settings. A copy of the current data is kept in the data folder.",
                        "Restore",
                        vec![TextField::new("Backup password", true)],
                    );
                }
            }
            Action::CheckUpdates => self.check_updates(true),
            Action::RestartToUpdate => {
                if self.busy.is_some() {
                    self.toast("Please wait until the current switch finishes.", false);
                } else {
                    match crate::update::restart() {
                        Ok(()) => unsafe {
                            let _ = DestroyWindow(self.hwnd); // saves and exits; the new version waits for this
                        },
                        Err(e) => self.toast(&e, true),
                    }
                }
            }
            Action::Licenses => {
                self.modal = Some(Modal::Licenses { scroll: 0.0 });
                self.licenses_layout = None;
            }
            Action::Launch(p) => {
                let r = match p {
                    Platform::Steam => match &self.steam_dir {
                        Some(d) => steam::start(d),
                        None => Err("Steam is not installed.".into()),
                    },
                    Platform::BattleNet => battlenet::start(),
                    Platform::Riot => riot::start_client(),
                };
                match r {
                    Ok(()) => self.toast(&format!("Starting {}\u{2026}", if p == Platform::Riot { "Riot Client" } else { p.name() }), false),
                    Err(e) => self.toast(&e, true),
                }
            }
            Action::LastUsed(p) => match self.data.platform(p).last_used.clone() {
                Some(id) if self.data.platform(p).find(&id).is_some() => self.switch_to(p, id, false),
                _ => self.toast("No account has been used yet.", false),
            },
            Action::ClearClipboard => {
                if self.paste.is_some() {
                    self.end_paste_session();
                } else if paste::clear_clipboard() {
                    self.toast("Clipboard cleared.", false);
                } else {
                    self.toast("The clipboard is busy. Try again.", true);
                }
            }
            Action::CloseLaunchers => {
                let mut games = Vec::new();
                if steam::running_game() != 0 {
                    games.push("a Steam game".to_string());
                }
                if let Some(g) = battlenet::running_game() {
                    games.push(g);
                }
                if let Some(g) = riot::running_game() {
                    games.push(g);
                }
                let any = winsys::is_running(&["steam.exe"]) || winsys::is_running(&battlenet::LAUNCHER) || winsys::is_running(&riot::CLIENT_PROCESSES);
                if !any && games.is_empty() {
                    return self.toast("No launchers are running.", false);
                }
                if games.is_empty() {
                    self.confirm("Close launchers?", "Steam, Battle.net and Riot Client will be closed.", "Close launchers", false, Pending::CloseLaunchers);
                } else {
                    self.confirm(
                        "Games are running",
                        &format!("Closing the launchers also closes {}. Unsaved progress may be lost.", games.join(", ")),
                        "Close everything",
                        true,
                        Pending::CloseLaunchers,
                    );
                }
            }
            Action::ModalButton(i) => self.modal_button(i),
            Action::MenuItem(i) => self.menu_command(i),
            Action::CancelPaste => self.end_paste_session(),
        }
    }

    fn set_dim_from_x(&mut self, x: f32) {
        if let Some((r, _)) = self.hits.iter().rev().find(|(_, h)| *h == Hit::Act(Action::DimSlider)) {
            let track = r.inset(10.0, 0.0);
            let t = ((x - track.l) / track.w().max(1.0)).clamp(0.0, 1.0);
            let v = (t * 0.9 * 100.0).round() / 100.0;
            if (v - self.data.settings.background_dim).abs() > 0.001 {
                self.data.settings.background_dim = v;
                self.invalidate();
            }
        }
    }

    fn scroll_by(&mut self, dy: f32) {
        if let Some(Modal::Licenses { scroll }) = self.modal.as_mut() {
            let max = self.licenses_layout.as_ref().map(|l| l.2).unwrap_or(0.0);
            *scroll = (*scroll + dy).clamp(0.0, (max - 200.0).max(0.0));
            self.invalidate();
            return;
        }
        if self.modal.is_some() || self.menu.is_some() {
            return;
        }
        let max = (self.content_h - self.view_h).max(0.0);
        let s = self.scroll.entry(self.page).or_insert(0.0);
        *s = (*s + dy).clamp(0.0, max);
        self.invalidate();
    }

    // ------------------------------------------------------------------ keyboard

    fn focused_field(&mut self) -> Option<&mut TextField> {
        match self.modal.as_mut() {
            Some(Modal::Form { fields, focus, .. }) => fields.get_mut(*focus),
            Some(_) => None,
            None => matches!(self.page, Page::Platform(_)).then_some(&mut self.search),
        }
    }

    fn on_char(&mut self, ch: u16) {
        if self.busy.is_some() || self.menu.is_some() || ch < 0x20 {
            return;
        }
        let searching = self.modal.is_none();
        if let Some(f) = self.focused_field() {
            f.insert_units(&[ch]);
            if searching {
                self.scroll.insert(self.page, 0.0);
            }
            self.invalidate();
        }
    }

    fn clipboard_text(&self) -> Vec<u16> {
        let mut out = Vec::new();
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_ok() {
                if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                    let hg = HGLOBAL(h.0);
                    let p = GlobalLock(hg) as *const u16;
                    if !p.is_null() {
                        let mut n = 0;
                        while *p.add(n) != 0 && n < 4096 {
                            n += 1;
                        }
                        out = std::slice::from_raw_parts(p, n).to_vec();
                        let _ = GlobalUnlock(hg);
                    }
                }
                let _ = CloseClipboard();
            }
        }
        // single line only
        if let Some(i) = out.iter().position(|&u| u == 13 || u == 10) {
            out.truncate(i);
        }
        out
    }

    fn on_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let ctrl = key_down(VK_CONTROL);
        if self.busy.is_some() {
            return true;
        }
        if self.menu.is_some() {
            if vk == VK_ESCAPE {
                self.menu = None;
                self.invalidate();
            }
            return true;
        }
        if let Some(m) = self.modal.as_mut() {
            match vk {
                VK_ESCAPE => self.modal_button(1),
                VK_RETURN => {
                    if !matches!(m, Modal::Licenses { .. }) {
                        self.modal_button(0)
                    } else {
                        self.modal_button(1)
                    }
                }
                VK_TAB => {
                    if let Modal::Form { fields, focus, .. } = m {
                        let n = fields.len();
                        *focus = if key_down(VK_SHIFT) { (*focus + n - 1) % n } else { (*focus + 1) % n };
                        fields[*focus].select_all();
                    }
                }
                VK_PRIOR => self.scroll_by(-300.0),
                VK_NEXT => self.scroll_by(300.0),
                _ => return self.edit_key(vk, ctrl),
            }
            self.invalidate();
            return true;
        }
        match vk {
            VK_ESCAPE => {
                if !self.search.is_empty() {
                    self.search.clear();
                } else if matches!(self.page, Page::Platform(_)) {
                    self.page = Page::Home;
                }
                self.invalidate();
                true
            }
            VK_PRIOR => {
                self.scroll_by(-300.0);
                true
            }
            VK_NEXT => {
                self.scroll_by(300.0);
                true
            }
            _ => self.edit_key(vk, ctrl),
        }
    }

    fn edit_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool) -> bool {
        let paste_text = if ctrl && vk == VK_V { Some(self.clipboard_text()) } else { None };
        let Some(f) = self.focused_field() else { return false };
        match vk {
            VK_BACK => f.backspace(),
            VK_DELETE => f.delete(),
            VK_LEFT => f.left(),
            VK_RIGHT => f.right(),
            VK_HOME => f.home(),
            VK_END => f.end(),
            VK_A if ctrl => f.select_all(),
            VK_V if ctrl => {
                let mut t = paste_text.unwrap_or_default();
                f.insert_units(&t);
                crate::util::zeroize_u16(&mut t);
            }
            _ => return false,
        }
        self.invalidate();
        true
    }

    // ------------------------------------------------------------------ mouse

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        let h = self.hit_at(x, y);
        let (dx, dy) = self.dip(x, y);
        if self.menu.is_some() && !matches!(h, Hit::Act(Action::MenuItem(_)) | Hit::Panel) {
            self.menu = None;
            self.invalidate();
            return;
        }
        self.pressed = h;
        unsafe {
            SetCapture(self.hwnd);
        }
        match h {
            Hit::Act(Action::DimSlider) => {
                self.slider_drag = true;
                self.set_dim_from_x(dx);
            }
            Hit::Act(Action::BgSlider(i)) => {
                self.bg_slider = Some(i);
                self.set_bg_slider(i, dx);
            }
            Hit::Field(i) => {
                if let Some(Modal::Form { focus, .. }) = self.modal.as_mut() {
                    *focus = i as usize;
                }
            }
            Hit::Row(k) if self.search.is_empty() && self.busy.is_none() => {
                self.drag = Some(Drag { from: k as usize, start: (dx, dy), pos: (dx, dy), active: false, target: k as usize });
            }
            _ => {}
        }
        self.invalidate();
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        if self.slider_drag {
            self.set_dim_from_x(dx);
            return;
        }
        if let Some(i) = self.bg_slider {
            self.set_bg_slider(i, dx);
            return;
        }
        if let Some(d) = self.drag.as_mut() {
            d.pos = (dx, dy);
            if !d.active && ((dx - d.start.0).abs() > 5.0 || (dy - d.start.1).abs() > 5.0) {
                d.active = true;
            }
            if d.active {
                // Drop target: the tile under the cursor (or nearest end).
                let target = self.hits.iter().rev().find_map(|(r, h)| match h {
                    Hit::Row(k) if r.contains(dx, dy) => Some(*k as usize),
                    _ => None,
                });
                if let Some(t) = target {
                    if let Some(d) = self.drag.as_mut() {
                        d.target = t;
                    }
                }
                self.invalidate();
                return;
            }
        }
        let h = self.hit_at(x, y);
        self.set_hover(if h == Hit::Caption { Hit::None } else { h });
    }

    fn on_lbutton_up(&mut self, x: i32, y: i32) {
        unsafe {
            let _ = ReleaseCapture();
        }
        if self.slider_drag {
            self.slider_drag = false;
            self.pressed = Hit::None;
            self.save();
            self.invalidate();
            return;
        }
        if self.bg_slider.take().is_some() {
            self.pressed = Hit::None;
            self.invalidate();
            return;
        }
        if let Some(d) = self.drag.take() {
            if d.active {
                self.pressed = Hit::None;
                if let Page::Platform(p) = self.page {
                    if d.from != d.target {
                        self.data.platform_mut(p).move_display(d.from, d.target);
                        self.save();
                    }
                }
                self.invalidate();
                return;
            }
        }
        let h = self.hit_at(x, y);
        let pressed = std::mem::replace(&mut self.pressed, Hit::None);
        if h == pressed {
            self.activate(h);
        }
        self.invalidate();
    }

    fn on_rbutton_up(&mut self, x: i32, y: i32) {
        if self.modal.is_some() || self.busy.is_some() {
            return;
        }
        if let Hit::Cross(k) | Hit::CrossStar(k) | Hit::CrossMore(k) = self.hit_at(x, y) {
            let (dx, dy) = self.dip(x, y);
            return self.open_cross_menu(k, dx, dy);
        }
        if let (Hit::Row(k) | Hit::Star(k) | Hit::More(k), Page::Platform(p)) = (self.hit_at(x, y), self.page) {
            if let Some(&idx) = self.visible(p).get(k as usize) {
                let (dx, dy) = self.dip(x, y);
                self.open_menu(p, idx, dx, dy);
            }
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(app) = app_mut(hwnd) else {
            if msg == WM_NCCALCSIZE && wp.0 != 0 {
                return LRESULT(0);
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        if msg == app.taskbar_created && msg != 0 {
            // Explorer restarted: the tray icon must be added again.
            app.tray_icon = false;
            app.sync_tray();
            return LRESULT(0);
        }
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                // Remove the standard caption/frame; the client area covers the whole window.
                // When maximized, Windows places the window partly off-screen by the frame size,
                // so inset by that amount to keep content on the monitor.
                if IsZoomed(hwnd).as_bool() {
                    let params = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                    let dpi = GetDpiForWindow(hwnd);
                    let frame = GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let r = &mut params.rgrc[0];
                    r.left += frame;
                    r.top += frame;
                    r.right -= frame;
                    r.bottom -= frame;
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                let (sx, sy) = lparam_point(lp);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                let s = app.scale();
                if !IsZoomed(hwnd).as_bool() {
                    let b = (th::RESIZE_BORDER * s) as i32;
                    let (w, h) = (app.px_w as i32, app.px_h as i32);
                    let (l, r, t, bo) = (pt.x < b, pt.x >= w - b, pt.y < b, pt.y >= h - b);
                    let ht = match (l, r, t, bo) {
                        (true, _, true, _) => HTTOPLEFT,
                        (_, true, true, _) => HTTOPRIGHT,
                        (true, _, _, true) => HTBOTTOMLEFT,
                        (_, true, _, true) => HTBOTTOMRIGHT,
                        (true, _, _, _) => HTLEFT,
                        (_, true, _, _) => HTRIGHT,
                        (_, _, true, _) => HTTOP,
                        (_, _, _, true) => HTBOTTOM,
                        _ => HTNOWHERE,
                    };
                    if ht != HTNOWHERE {
                        return LRESULT(ht as isize);
                    }
                }
                match app.hit_at(pt.x, pt.y) {
                    Hit::Caption => LRESULT(HTCAPTION as isize),
                    _ => LRESULT(HTCLIENT as isize),
                }
            }
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                if matches!(app.hover, Hit::Field(_) | Hit::Search) {
                    if let Ok(c) = LoadCursorW(None, IDC_IBEAM) {
                        SetCursor(Some(c));
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                let s = GetDpiForWindow(hwnd) as f32 / 96.0;
                mmi.ptMinTrackSize = POINT { x: (th::MIN_W * s) as i32, y: (th::MIN_H * s) as i32 };
                LRESULT(0)
            }
            WM_SIZE => {
                let (w, h) = ((lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
                app.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
                if wp.0 as u32 == SIZE_MINIMIZED {
                    // Free the cached, window-sized background while nothing is visible.
                    app.drop_bg_all();
                    return LRESULT(0);
                }
                if w > 0 && h > 0 && (w != app.px_w || h != app.px_h) {
                    app.px_w = w;
                    app.px_h = h;
                    if let Some(dev) = app.dev.as_mut() {
                        if dev.resize(w, h, app.dpi).is_err() {
                            app.dev = None;
                        }
                    }
                    if !app.in_sizemove {
                        app.drop_bg();
                    }
                    app.licenses_layout = None;
                    app.render();
                    let _ = ValidateRect(Some(hwnd), None);
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as f32;
                app.dpi = dpi;
                if let Some(dev) = app.dev.as_ref() {
                    dev.dc.SetDpi(dpi, dpi);
                }
                app.drop_bg();
                app.steam_logo = None;
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                if let Some(dev) = app.dev.as_mut() {
                    if dev.resize(app.px_w, app.px_h, dpi).is_err() {
                        app.dev = None;
                    }
                }
                app.invalidate();
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                app.render();
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_ENTERSIZEMOVE => {
                // While dragging the border the cached background is stretched; it is rebuilt once at the end.
                app.in_sizemove = true;
                LRESULT(0)
            }
            WM_EXITSIZEMOVE => {
                app.in_sizemove = false;
                if app.bg_cache_size != (app.px_w, app.px_h) || app.bg_cache.is_none() {
                    app.drop_bg();
                }
                app.invalidate();
                LRESULT(0)
            }
            WM_ACTIVATEAPP => {
                if wp.0 != 0 && app.busy.is_none() {
                    // Pick up data changed by another program, and accounts added or switched outside meeeh (no polling).
                    if !app.read_only {
                        app.reload_if_changed_on_disk();
                    }
                    app.detect_all();
                    app.invalidate();
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if !app.tracking {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                    app.tracking = true;
                }
                let (x, y) = lparam_point(lp);
                app.on_mouse_move(x, y);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                app.tracking = false;
                if app.drag.is_none() {
                    app.set_hover(Hit::None);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_point(lp);
                app.on_lbutton_down(x, y);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lp);
                app.on_lbutton_up(x, y);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = lparam_point(lp);
                app.on_rbutton_up(x, y);
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if app.slider_drag {
                    app.slider_drag = false;
                    app.save();
                }
                app.bg_slider = None;
                if app.drag.as_ref().is_some_and(|d| d.active) {
                    app.drag = None;
                    app.invalidate();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
                app.scroll_by(-delta / 120.0 * 56.0);
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if app.on_key(VIRTUAL_KEY(wp.0 as u16)) {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wp, lp)
                }
            }
            WM_CHAR => {
                app.on_char(wp.0 as u16);
                LRESULT(0)
            }
            WM_TIMER => {
                match wp.0 {
                    ANIM_TIMER => app.on_anim_timer(),
                    TOAST_TIMER => {
                        let _ = KillTimer(Some(hwnd), TOAST_TIMER);
                        app.toast = None;
                        app.invalidate();
                    }
                    COPIED_TIMER => {
                        let _ = KillTimer(Some(hwnd), COPIED_TIMER);
                        app.cross_copied = None;
                        app.invalidate();
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_WORK => {
                let w = Box::from_raw(lp.0 as *mut Work);
                app.on_work(*w);
                LRESULT(0)
            }
            WM_UPDATE => {
                let m = Box::from_raw(lp.0 as *mut UpdateMsg);
                app.on_update(*m);
                LRESULT(0)
            }
            WM_PASTE_EVENT => {
                app.on_paste_event(wp.0);
                LRESULT(0)
            }
            tray::WM_TRAY => {
                match (lp.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => app.show_window(),
                    WM_RBUTTONUP | WM_CONTEXTMENU => match tray::menu(hwnd) {
                        tray::CMD_OPEN => app.show_window(),
                        tray::CMD_EXIT => app.exit(),
                        _ => {}
                    },
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                // Alt+F4 and taskbar "Close window" behave like the close button.
                app.request_close();
                LRESULT(0)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    app.remember_window();
                    app.save();
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                app.remember_window();
                app.save();
                app.end_paste_session();
                if app.tray_icon {
                    tray::remove(hwnd);
                }
                let _ = KillTimer(Some(hwnd), ANIM_TIMER);
                let p = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut App;
                if !p.is_null() {
                    drop(Box::from_raw(p));
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn civil_dates() {
        assert_eq!(super::civil(0), (1970, 1, 1));
        assert_eq!(super::civil(20_454), (2026, 1, 1));
        assert_eq!(super::civil(19_782), (2024, 2, 29));
    }
}
