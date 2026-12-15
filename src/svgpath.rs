//! Minimal SVG path-data parser that builds a Direct2D path geometry.
//! Supports M L H V C S Q T Z (absolute and relative). Arcs are not needed by our icons.

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows_numerics::Vector2;

struct Tokens<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Tokens<'a> {
    fn skip_sep(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b',' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    fn peek_cmd(&mut self) -> Option<u8> {
        self.skip_sep();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() { Some(c) } else { None }
    }
    fn at_end(&mut self) -> bool {
        self.skip_sep();
        self.i >= self.s.len()
    }
    fn num(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.i;
        let s = self.s;
        let mut i = self.i;
        if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
            i += 1;
        }
        let mut seen_dot = false;
        let mut digits = 0;
        while i < s.len() {
            match s[i] {
                b'0'..=b'9' => { digits += 1; i += 1; }
                b'.' if !seen_dot => { seen_dot = true; i += 1; }
                _ => break,
            }
        }
        if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
            let mut j = i + 1;
            if j < s.len() && (s[j] == b'-' || s[j] == b'+') { j += 1; }
            if j < s.len() && s[j].is_ascii_digit() {
                i = j;
                while i < s.len() && s[i].is_ascii_digit() { i += 1; }
            }
        }
        if digits == 0 {
            return None;
        }
        self.i = i;
        std::str::from_utf8(&s[start..i]).ok()?.parse().ok()
    }
}

const fn v(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Quad(f32, f32, f32, f32),
    Close,
}

/// Parses SVG path data into absolute segments.
pub fn parse(d: &str) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut t = Tokens { s: d.as_bytes(), i: 0 };
    let (mut cx, mut cy) = (0.0f32, 0.0f32); // current point
    let (mut sx, mut sy) = (0.0f32, 0.0f32); // subpath start
    let (mut lcx, mut lcy) = (0.0f32, 0.0f32); // last control point (for S/T)
    let mut last = b' ';
    let mut cmd = b' ';
    while !t.at_end() {
        if let Some(c) = t.peek_cmd() {
            cmd = c;
            t.i += 1;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (Some(x), Some(y)) = (t.num(), t.num()) else { break };
                cx = ox + x; cy = oy + y; sx = cx; sy = cy;
                out.push(Seg::Move(cx, cy));
            }
            b'L' => {
                let (Some(x), Some(y)) = (t.num(), t.num()) else { break };
                cx = ox + x; cy = oy + y;
                out.push(Seg::Line(cx, cy));
            }
            b'H' => {
                let Some(x) = t.num() else { break };
                cx = ox + x;
                out.push(Seg::Line(cx, cy));
            }
            b'V' => {
                let Some(y) = t.num() else { break };
                cy = oy + y;
                out.push(Seg::Line(cx, cy));
            }
            b'C' | b'S' => {
                let (x1, y1) = if cmd.to_ascii_uppercase() == b'C' {
                    let (Some(a), Some(b)) = (t.num(), t.num()) else { break };
                    (ox + a, oy + b)
                } else if matches!(last, b'C' | b'S') {
                    (2.0 * cx - lcx, 2.0 * cy - lcy)
                } else {
                    (cx, cy)
                };
                let (Some(a), Some(b), Some(c), Some(d)) = (t.num(), t.num(), t.num(), t.num()) else { break };
                let (x2, y2, x, y) = (ox + a, oy + b, ox + c, oy + d);
                out.push(Seg::Cubic(x1, y1, x2, y2, x, y));
                lcx = x2; lcy = y2; cx = x; cy = y;
            }
            b'Q' | b'T' => {
                let (x1, y1) = if cmd.to_ascii_uppercase() == b'Q' {
                    let (Some(a), Some(b)) = (t.num(), t.num()) else { break };
                    (ox + a, oy + b)
                } else if matches!(last, b'Q' | b'T') {
                    (2.0 * cx - lcx, 2.0 * cy - lcy)
                } else {
                    (cx, cy)
                };
                let (Some(c), Some(d)) = (t.num(), t.num()) else { break };
                let (x, y) = (ox + c, oy + d);
                out.push(Seg::Quad(x1, y1, x, y));
                lcx = x1; lcy = y1; cx = x; cy = y;
            }
            b'Z' => {
                out.push(Seg::Close);
                cx = sx; cy = sy;
            }
            _ => break, // unsupported command (e.g. arcs): stop rather than draw garbage
        }
        last = cmd.to_ascii_uppercase();
    }
    out
}

/// Builds a filled (even-odd) geometry from SVG path data.
pub fn build(factory: &ID2D1Factory1, d: &str) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
        let mut open = false;
        for seg in parse(d) {
            match seg {
                Seg::Move(x, y) => {
                    if open { sink.EndFigure(D2D1_FIGURE_END_CLOSED); }
                    sink.BeginFigure(v(x, y), D2D1_FIGURE_BEGIN_FILLED);
                    open = true;
                }
                Seg::Line(x, y) => sink.AddLine(v(x, y)),
                Seg::Cubic(a, b, c, d, x, y) => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(a, b), point2: v(c, d), point3: v(x, y) }),
                Seg::Quad(a, b, x, y) => sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(a, b), point2: v(x, y) }),
                Seg::Close => {
                    if open { sink.EndFigure(D2D1_FIGURE_END_CLOSED); open = false; }
                }
            }
        }
        if open { sink.EndFigure(D2D1_FIGURE_END_CLOSED); }
        sink.Close()?;
        Ok(geo)
    }
}

/// Builds an open/closed polyline geometry (for stroked UI icons).
pub fn polyline(factory: &ID2D1Factory1, figures: &[(&[(f32, f32)], bool)]) -> Result<ID2D1PathGeometry1> {
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        for (pts, closed) in figures {
            let Some(first) = pts.first() else { continue };
            sink.BeginFigure(v(first.0, first.1), D2D1_FIGURE_BEGIN_HOLLOW);
            for p in &pts[1..] {
                sink.AddLine(v(p.0, p.1));
            }
            sink.EndFigure(if *closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        }
        sink.Close()?;
        Ok(geo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_icon_bounds() {
        let segs = parse(crate::assets::svg_path_data(crate::assets::STEAM_SVG));
        let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        let moves = segs.iter().filter(|s| matches!(s, Seg::Move(..))).count();
        for s in &segs {
            let (x, y) = match *s { Seg::Move(x, y) | Seg::Line(x, y) | Seg::Cubic(_, _, _, _, x, y) | Seg::Quad(_, _, x, y) => (x, y), Seg::Close => continue };
            minx = minx.min(x); maxx = maxx.max(x); miny = miny.min(y); maxy = maxy.max(y);
        }
        eprintln!("segs={} moves={moves} x={minx}..{maxx} y={miny}..{maxy}", segs.len());
        assert!(moves >= 8, "steam icon has 8+ subpaths");
        assert!(minx < 20.0 && maxx > 480.0, "x range {minx}..{maxx}");
    }

    #[test]
    fn numbers_without_separators() {
        let mut t = Tokens { s: b"1.5.5-3e2-.25", i: 0 };
        assert_eq!(t.num(), Some(1.5));
        assert_eq!(t.num(), Some(0.5));
        assert_eq!(t.num(), Some(-300.0));
        assert_eq!(t.num(), Some(-0.25));
        assert_eq!(t.num(), None);
    }
}
