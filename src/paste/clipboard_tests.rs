//! Integration tests against the real Windows clipboard (delayed rendering, exclusion formats,
//! ownership changes). Key state and the foreground window are simulated; everything else is real.
//! Dummy credentials only. The user's clipboard text is saved and restored around the test.

use super::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake {
    gesture: Cell<bool>,
    any_down: Cell<bool>,
    fg: Cell<isize>,
    fg_target: Cell<bool>,
    now: Cell<u64>,
}

struct FakeEnv(Rc<Fake>);
impl Env for FakeEnv {
    fn paste_gesture(&self) -> bool {
        self.0.gesture.get()
    }
    fn any_paste_key_down(&self) -> bool {
        self.0.any_down.get()
    }
    fn foreground(&self) -> (isize, bool) {
        (self.0.fg.get(), self.0.fg_target.get())
    }
    fn now_ms(&self) -> u64 {
        self.0.now.get()
    }
}

fn pump_until(mut done: impl FnMut() -> bool, max_ms: u64) {
    let start = std::time::Instant::now();
    unsafe {
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if done() || start.elapsed().as_millis() as u64 > max_ms {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

/// Reads the clipboard text from another thread (like another application would) while this
/// thread keeps pumping messages so the owner can answer WM_RENDERFORMAT.
fn read_text() -> Option<String> {
    let h = std::thread::spawn(|| unsafe {
        for _ in 0..50 {
            if OpenClipboard(None).is_ok() {
                let r = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().map(|h| {
                    let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                    let _ = GlobalUnlock(HGLOBAL(h.0));
                    s
                });
                let _ = CloseClipboard();
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    });
    pump_until(|| h.is_finished(), 5000);
    h.join().unwrap()
}

fn format_available(f: u32) -> bool {
    unsafe { IsClipboardFormatAvailable(f).is_ok() }
}

fn write_text_from_other_thread(s: &'static str) {
    let h = std::thread::spawn(move || unsafe {
        for _ in 0..50 {
            if OpenClipboard(None).is_ok() {
                let _ = EmptyClipboard();
                let mut w: Vec<u16> = s.encode_utf16().collect();
                w.push(0);
                set_text(&w);
                let _ = CloseClipboard();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    pump_until(|| h.is_finished(), 5000);
    h.join().unwrap();
}

struct Harness {
    fake: Rc<Fake>,
    events: Rc<RefCell<Vec<Event>>>,
    ctl: Box<Controller>,
}

fn harness() -> Harness {
    let fake = Rc::new(Fake::default());
    fake.fg.set(7);
    let events = Rc::new(RefCell::new(Vec::new()));
    let ev2 = events.clone();
    let ctl = Controller::new(Box::new(FakeEnv(fake.clone())), Box::new(move |e| ev2.borrow_mut().push(e))).unwrap();
    Harness { fake, events, ctl }
}

fn provider() -> SecretProvider {
    Box::new(|s| Ok(Secret::from_str(match s {
        Stage::Username => "test-user-meeeh",
        Stage::Password => "test-pass-meeeh",
    })))
}

impl Harness {
    fn release_keys(&self) {
        self.fake.gesture.set(false);
        self.fake.any_down.set(false);
        self.fake.now.set(self.fake.now.get() + 500);
    }
    fn press(&self) {
        self.fake.gesture.set(true);
        self.fake.any_down.set(true);
    }
    fn last(&self) -> Option<Event> {
        self.events.borrow().last().copied()
    }
}

#[test]
fn real_clipboard_sequence() {
    // Preserve whatever text the developer had on the clipboard.
    let saved = read_text();
    let [monitor, history, cloud] = exclusion_format_ids();

    // 1. Happy path with repeated reads inside one gesture.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        assert!(format_available(history) && format_available(cloud) && format_available(monitor), "exclusion formats must be offered");
        h.fake.fg_target.set(true);
        h.press();
        assert_eq!(read_text().as_deref(), Some("test-user-meeeh"));
        for _ in 0..5 {
            assert_eq!(read_text().as_deref(), Some("test-user-meeeh"), "re-reads during one paste must not advance");
        }
        assert_eq!(h.last(), Some(Event::Delivered(Stage::Username)));
        h.release_keys();
        pump_until(|| h.last() == Some(Event::Armed(Stage::Password)), 2000);
        assert_eq!(h.last(), Some(Event::Armed(Stage::Password)));
        assert!(format_available(history), "password offer also carries exclusion formats");
        h.press();
        assert_eq!(read_text().as_deref(), Some("test-pass-meeeh"));
        h.release_keys();
        pump_until(|| h.last() == Some(Event::Finished), 2000);
        assert_eq!(h.last(), Some(Event::Finished), "events: {:?}", h.events.borrow());
        let after = read_text();
        assert!(after.is_none() || after.as_deref() == Some(""), "clipboard is cleared after the password");
        assert!(!h.ctl.is_active());
    }

    // 2. Reads without a paste gesture get nothing and do not advance.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        h.fake.fg_target.set(true);
        assert_eq!(read_text().as_deref(), Some(""));
        pump_until(|| false, 100); // let the re-arm happen
        h.press();
        assert_eq!(read_text().as_deref(), Some("test-user-meeeh"));
        h.ctl.cancel(Cancel::User);
    }

    // 3. Paste into the wrong window cancels and leaves no credential behind.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        h.fake.fg_target.set(false);
        h.press();
        assert_eq!(read_text().as_deref(), Some(""));
        pump_until(|| h.last() == Some(Event::Cancelled(Cancel::WrongWindow)), 2000);
        assert_eq!(h.last(), Some(Event::Cancelled(Cancel::WrongWindow)));
        let t = read_text();
        assert!(t.is_none() || t.as_deref() == Some(""));
    }

    // 4. Focus leaving the Riot window after the username cancels and clears.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        h.fake.fg_target.set(true);
        h.press();
        assert_eq!(read_text().as_deref(), Some("test-user-meeeh"));
        h.ctl.simulate_foreground(1234);
        assert_eq!(h.last(), Some(Event::Cancelled(Cancel::TargetChanged)));
        let t = read_text();
        assert!(t.is_none() || t.as_deref() == Some(""), "username is wiped on cancel");
    }

    // 5. Timeout.
    {
        let mut h = harness();
        h.ctl.start(provider(), 1_000).unwrap();
        h.fake.now.set(5_000);
        pump_until(|| h.last() == Some(Event::Cancelled(Cancel::Timeout)), 2000);
        assert_eq!(h.last(), Some(Event::Cancelled(Cancel::Timeout)));
        h.fake.fg_target.set(true);
        h.press();
        let t = read_text();
        assert!(t.is_none() || t.as_deref() == Some(""));
    }

    // 6. Copying something else cancels without touching the new content.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        write_text_from_other_thread("user copied this");
        pump_until(|| h.last() == Some(Event::Cancelled(Cancel::ClipboardReplaced)), 2000);
        assert_eq!(h.last(), Some(Event::Cancelled(Cancel::ClipboardReplaced)));
        assert_eq!(read_text().as_deref(), Some("user copied this"));
    }

    // 7. User cancel.
    {
        let mut h = harness();
        h.ctl.start(provider(), 60_000).unwrap();
        h.ctl.cancel(Cancel::User);
        assert_eq!(h.last(), Some(Event::Cancelled(Cancel::User)));
        h.fake.fg_target.set(true);
        h.press();
        let t = read_text();
        assert!(t.is_none() || t.as_deref() == Some(""));
    }

    // Restore the developer's clipboard text.
    match saved {
        Some(s) if !s.is_empty() => {
            let leaked: &'static str = Box::leak(s.into_boxed_str());
            write_text_from_other_thread(leaked);
        }
        _ => {
            clear_clipboard();
        }
    }
    let _ = Arc::new(Mutex::new(()));
}
