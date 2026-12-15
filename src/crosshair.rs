//! VALORANT crosshair profile codes: parsing, a pixel-exact preview and copying. There is no built-in
//! library: every crosshair is one the user added.
//!
//! Code format (community-documented; Riot has not published it): `0;` then `key;value` pairs, with the
//! single tokens `P`, `A` and `S` starting the primary, aim-down-sights and sniper sections. Only the primary
//! crosshair is previewed. Defaults and colours follow the open-source Crosshair-Bridge parser
//! (github.com/spartytech/Crosshair-Bridge, src/lib/defaults.ts). Sizes are pixels at 1080p.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lines {
    pub show: bool,
    pub thickness: i32,
    pub length: i32,
    pub vertical: i32,
    pub offset: i32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crosshair {
    pub color: [u8; 3],
    pub outlines: bool,
    pub outline_thickness: i32,
    pub outline_opacity: f32,
    pub dot: bool,
    pub dot_size: i32,
    pub dot_opacity: f32,
    pub inner: Lines,
    pub outer: Lines,
}

const COLORS: [[u8; 3]; 8] = [
    [0xff, 0xff, 0xff], // white
    [0x00, 0xff, 0x00], // green
    [0x7f, 0xff, 0x00], // yellow green
    [0xdf, 0xff, 0x00], // green yellow
    [0xff, 0xff, 0x00], // yellow
    [0x00, 0xff, 0xff], // cyan
    [0xff, 0x00, 0xff], // pink
    [0xff, 0x00, 0x00], // red
];

/// Why a code was not accepted.
pub fn parse(code: &str) -> Result<Crosshair, String> {
    let code = code.trim();
    let toks: Vec<&str> = code.split(';').map(str::trim).collect();
    if toks.first() != Some(&"0") || code.len() > 2000 {
        return Err("A crosshair code starts with \"0;\", for example 0;P;c;5;h;0;0l;4;0o;2;0a;1;1b;0".into());
    }
    let mut kv: Vec<(&str, &str)> = Vec::new();
    let mut section = "";
    let mut i = 1;
    while i < toks.len() {
        let t = toks[i];
        if t.is_empty() {
            i += 1;
            continue;
        }
        if matches!(t, "P" | "A" | "S") {
            section = t;
            i += 1;
            continue;
        }
        let Some(v) = toks.get(i + 1).filter(|v| !v.is_empty()) else { return Err(format!("\"{t}\" has no value.")) };
        if !t.chars().all(|c| c.is_ascii_alphanumeric()) || t.len() > 3 {
            return Err(format!("\"{t}\" is not a crosshair setting."));
        }
        if section == "P" {
            kv.push((t, v));
        }
        i += 2;
    }
    let get = |k: &str| kv.iter().rev().find(|(key, _)| *key == k).map(|(_, v)| *v);
    let num = |k: &str, d: f32| -> Result<f32, String> {
        match get(k) {
            None => Ok(d),
            Some(v) => v.parse::<f32>().ok().filter(|f| f.is_finite()).ok_or_else(|| format!("\"{k}\" has an invalid value \"{v}\".")),
        }
    };
    let int = |k: &str, d: i32, max: i32| -> Result<i32, String> { Ok((num(k, d as f32)?.round() as i32).clamp(0, max)) };
    let unit = |k: &str, d: f32| -> Result<f32, String> { Ok(num(k, d)?.clamp(0.0, 1.0)) };
    let flag = |k: &str, d: bool| -> Result<bool, String> { Ok(num(k, if d { 1.0 } else { 0.0 })? != 0.0) };
    let ci = int("c", 0, 8)?;
    let color = if ci == 8 {
        match get("u") {
            Some(u) if u.len() >= 6 && u.is_char_boundary(6) && u[..6].chars().all(|c| c.is_ascii_hexdigit()) => {
                let h = |s: usize| u8::from_str_radix(&u[s..s + 2], 16).unwrap_or(255);
                [h(0), h(2), h(4)]
            }
            Some(u) => return Err(format!("\"{u}\" is not a colour.")),
            None => COLORS[0],
        }
    } else {
        COLORS[ci as usize]
    };
    let lines = |p: &str, show: bool, t: i32, l: i32, o: i32, a: f32| -> Result<Lines, String> {
        let length = int(&format!("{p}l"), l, 40)?;
        let independent = flag(&format!("{p}g"), false)?;
        Ok(Lines {
            show: flag(&format!("{p}b"), show)?,
            thickness: int(&format!("{p}t"), t, 20)?,
            length,
            // Without "allow vertical scaling" the vertical arms always match the horizontal ones.
            vertical: if independent { int(&format!("{p}v"), l, 40)? } else { length },
            offset: int(&format!("{p}o"), o, 40)?,
            opacity: unit(&format!("{p}a"), a)?,
        })
    };
    Ok(Crosshair {
        color,
        outlines: flag("h", true)?,
        outline_thickness: int("t", 1, 6)?.max(1),
        outline_opacity: unit("o", 0.5)?,
        dot: flag("d", false)?,
        dot_size: int("z", 2, 20)?.max(1),
        dot_opacity: unit("a", 1.0)?,
        inner: lines("0", true, 2, 6, 3, 0.8)?,
        outer: lines("1", true, 2, 2, 10, 0.35)?,
    })
}

/// A square picture of the crosshair, one pixel per game pixel: (side, straight RGBA).
pub fn rasterize(x: &Crosshair) -> (usize, Vec<u8>) {
    let sets: Vec<&Lines> = [&x.inner, &x.outer].into_iter().filter(|s| s.show && s.thickness > 0 && (s.length > 0 || s.vertical > 0)).collect();
    let pad = if x.outlines { x.outline_thickness } else { 0 } + 2;
    let mut extent = if x.dot { (x.dot_size + 1) / 2 } else { 0 };
    for s in &sets {
        extent = extent.max(s.thickness / 2 + 1 + s.offset + s.length.max(s.vertical));
    }
    // Odd line thickness is centred on a pixel, even thickness on a pixel corner (as in the game).
    let reference = sets.first().map(|s| s.thickness).unwrap_or(x.dot_size);
    let odd = reference % 2 == 1;
    let n = (2 * (extent + pad) + if odd { 1 } else { 0 }).max(3) as usize;
    let c = n as f32 / 2.0;
    let rect = |l: f32, t: f32, r: f32, b: f32| -> [i32; 4] { [l.round() as i32, t.round() as i32, r.round() as i32, b.round() as i32] };
    let arms = |s: &Lines| -> Vec<[i32; 4]> {
        let (t, o) = (s.thickness as f32, s.offset as f32);
        let (lh, lv) = (s.length as f32, s.vertical as f32);
        let mut v = Vec::new();
        // Right and bottom arms; left and top are their mirror images, so the shape is always symmetric.
        let n = n as i32;
        if s.length > 0 {
            let r = rect(c + o, c - t / 2.0, c + o + lh, c + t / 2.0);
            v.push(r);
            v.push([n - r[2], r[1], n - r[0], r[3]]);
        }
        if s.vertical > 0 {
            let r = rect(c - t / 2.0, c + o, c + t / 2.0, c + o + lv);
            v.push(r);
            v.push([r[0], n - r[3], r[2], n - r[1]]);
        }
        v
    };
    let dot = x.dot.then(|| {
        let z = x.dot_size as f32;
        vec![rect(c - z / 2.0, c - z / 2.0, c + z / 2.0, c + z / 2.0)]
    });
    let mask = |rects: &[[i32; 4]], grow: i32| -> Vec<bool> {
        let mut m = vec![false; n * n];
        for r in rects {
            for yy in (r[1] - grow).max(0)..(r[3] + grow).min(n as i32) {
                for xx in (r[0] - grow).max(0)..(r[2] + grow).min(n as i32) {
                    m[yy as usize * n + xx as usize] = true;
                }
            }
        }
        m
    };
    let mut px = vec![[0f32; 4]; n * n]; // straight colour + alpha, composited "source over"
    let paint = |px: &mut Vec<[f32; 4]>, m: &[bool], rgb: [u8; 3], a: f32| {
        if a <= 0.0 {
            return;
        }
        for (p, on) in px.iter_mut().zip(m) {
            if *on {
                let (sa, da) = (a, p[3]);
                let oa = sa + da * (1.0 - sa);
                for k in 0..3 {
                    p[k] = (rgb[k] as f32 / 255.0 * sa + p[k] * da * (1.0 - sa)) / oa.max(1e-6);
                }
                p[3] = oa;
            }
        }
    };
    let mut all: Vec<[i32; 4]> = Vec::new();
    let inner = if sets.iter().any(|s| std::ptr::eq(*s, &x.inner)) { arms(&x.inner) } else { Vec::new() };
    let outer = if sets.iter().any(|s| std::ptr::eq(*s, &x.outer)) { arms(&x.outer) } else { Vec::new() };
    all.extend(&inner);
    all.extend(&outer);
    if let Some(d) = &dot {
        all.extend(d);
    }
    if x.outlines && x.outline_opacity > 0.0 {
        let grown = mask(&all, x.outline_thickness);
        let filled = mask(&all, 0);
        let ring: Vec<bool> = grown.iter().zip(&filled).map(|(g, f)| *g && !*f).collect();
        paint(&mut px, &ring, [0, 0, 0], x.outline_opacity);
    }
    paint(&mut px, &mask(&outer, 0), x.color, x.outer.opacity);
    paint(&mut px, &mask(&inner, 0), x.color, x.inner.opacity);
    if let Some(d) = &dot {
        paint(&mut px, &mask(d, 0), x.color, x.dot_opacity);
    }
    let rgba = px.iter().flat_map(|p| [(p[0] * 255.0).round() as u8, (p[1] * 255.0).round() as u8, (p[2] * 255.0).round() as u8, (p[3] * 255.0).round() as u8]).collect();
    (n, rgba)
}

/// Puts text on the clipboard (plain Unicode text only).
pub fn copy_text(owner: HWND, text: &str) -> bool {
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(Some(owner)).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            return false;
        }
        let mut ok = false;
        if EmptyClipboard().is_ok() {
            if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
                let p = GlobalLock(h) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                    let _ = GlobalUnlock(h);
                    ok = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0))).is_ok();
                }
                if !ok {
                    let _ = GlobalFree(Some(h));
                }
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the picture as text: '#' crosshair colour, 'o' outline, '.' empty (alpha > 0.5 counts).
    fn ascii(code: &str) -> Vec<String> {
        let x = parse(code).unwrap();
        let (n, px) = rasterize(&x);
        let rows: Vec<String> = (0..n)
            .map(|y| {
                (0..n)
                    .map(|i| {
                        let p = &px[(y * n + i) * 4..(y * n + i) * 4 + 4];
                        if p[3] < 60 {
                            '.'
                        } else if p[0] < 40 && p[1] < 40 && p[2] < 40 {
                            'o'
                        } else {
                            '#'
                        }
                    })
                    .collect()
            })
            .collect();
        // trim empty border
        let keep: Vec<usize> = (0..n).filter(|&y| rows[y].contains(|c| c != '.')).collect();
        let (t, b) = (keep[0], keep[keep.len() - 1]);
        let cols: Vec<usize> = (0..n).filter(|&i| rows[t..=b].iter().any(|r| r.as_bytes()[i] != b'.')).collect();
        let (l, r) = (cols[0], cols[cols.len() - 1]);
        rows[t..=b].iter().map(|row| row[l..=r].to_string()).collect()
    }

    #[test]
    fn defaults_match_the_documented_values() {
        let x = parse("0").unwrap();
        assert_eq!(x.color, [255, 255, 255]);
        assert!(x.outlines && !x.dot);
        assert_eq!((x.outline_thickness, x.outline_opacity, x.dot_size, x.dot_opacity), (1, 0.5, 2, 1.0));
        assert_eq!(x.inner, Lines { show: true, thickness: 2, length: 6, vertical: 6, offset: 3, opacity: 0.8 });
        assert_eq!(x.outer, Lines { show: true, thickness: 2, length: 2, vertical: 2, offset: 10, opacity: 0.35 });
    }

    #[test]
    fn reads_colours_sections_and_vertical_scaling() {
        let x = parse("0;P;c;5;h;0;0l;4;0o;2;0a;1;1b;0;A;c;7;S;c;1").unwrap();
        assert_eq!(x.color, [0, 255, 255], "primary colour, not the ADS/sniper one");
        assert!(!x.outlines && !x.outer.show);
        assert_eq!((x.inner.length, x.inner.offset, x.inner.opacity), (4, 2, 1.0));
        assert_eq!(parse("0;P;c;8;u;FF99FFFF").unwrap().color, [0xff, 0x99, 0xff]);
        assert_eq!(parse("0;P;u;FF99FFFF").unwrap().color, [255, 255, 255], "u only counts with c;8");
        assert_eq!(parse("0;P;0l;4;0v;3").unwrap().inner.vertical, 4, "0v needs 0g");
        assert_eq!(parse("0;P;0l;4;0v;3;0g;1").unwrap().inner.vertical, 3);
        assert_eq!(parse("0;P;c;8;b;1;u;000000FF").unwrap().color, [0, 0, 0]);
    }

    #[test]
    fn rejects_what_is_not_a_code() {
        for bad in ["", "hello", "1;P;c;5", "0;P;c", "0;P;c;x", "0;P;c;8;u;zz", "0;P;0I;4;1:d;1"] {
            assert!(parse(bad).is_err(), "{bad:?} accepted");
        }
    }

    #[test]
    fn tenz_style_plus_is_pixel_exact() {
        // Cyan, no outlines, inner lines 2 thick, 4 long, offset 2; no outer lines.
        let a = ascii("0;P;c;5;h;0;0l;4;0o;2;0a;1;1b;0");
        let want = [
            ".....##.....",
            ".....##.....",
            ".....##.....",
            ".....##.....",
            "............",
            "####....####",
            "####....####",
            "............",
            ".....##.....",
            ".....##.....",
            ".....##.....",
            ".....##.....",
        ];
        assert_eq!(a, want, "\n{}", a.join("\n"));
    }

    #[test]
    fn dot_with_outline_is_pixel_exact() {
        // Demon1-style: dot only (size 2), outline 1px at full opacity.
        let a = ascii("0;s;1;P;o;1;d;1;m;1;0b;0;1b;0");
        assert_eq!(a, ["oooo", "o##o", "o##o", "oooo"], "\n{}", a.join("\n"));
        // Odd thickness lines are centred on a pixel: 1px thick, 3 long, offset 1, outline off.
        let a = ascii("0;P;h;0;0t;1;0l;3;0o;1;0a;1;1b;0");
        assert_eq!(a.len(), 9);
        assert_eq!(a[4], "###...###");
        assert_eq!(a[0], "....#....");
    }
}
