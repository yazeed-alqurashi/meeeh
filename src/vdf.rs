//! Valve KeyValues (text VDF) parser and writer that preserves key order.

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Str(String),
    Obj(Vec<(String, Node)>),
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Obj(v) => v.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, n)| n),
            _ => None,
        }
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Node> {
        match self {
            Node::Obj(v) => v.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, n)| n),
            _ => None,
        }
    }
    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Node::Str(s)) => Some(s),
            _ => None,
        }
    }
    /// Sets a string value, preserving the original key spelling if present.
    pub fn set(&mut self, key: &str, value: &str) {
        if let Node::Obj(v) = self {
            if let Some((_, n)) = v.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                *n = Node::Str(value.to_string());
            } else {
                v.push((key.to_string(), Node::Str(value.to_string())));
            }
        }
    }
    pub fn entries(&self) -> &[(String, Node)] {
        match self {
            Node::Obj(v) => v,
            _ => &[],
        }
    }
    pub fn entries_mut(&mut self) -> Option<&mut Vec<(String, Node)>> {
        match self {
            Node::Obj(v) => Some(v),
            _ => None,
        }
    }
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

#[derive(Debug, PartialEq)]
enum Tok {
    Str(String),
    Open,
    Close,
}

impl<'a> P<'a> {
    fn skip_ws(&mut self) {
        loop {
            while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.s[self.i..].starts_with(b"//") {
                while self.i < self.s.len() && self.s[self.i] != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            break;
        }
    }
    fn next(&mut self) -> Result<Option<Tok>, String> {
        self.skip_ws();
        let Some(&c) = self.s.get(self.i) else { return Ok(None) };
        match c {
            b'{' => {
                self.i += 1;
                Ok(Some(Tok::Open))
            }
            b'}' => {
                self.i += 1;
                Ok(Some(Tok::Close))
            }
            b'"' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    let Some(&c) = self.s.get(self.i) else { return Err("unterminated string".into()) };
                    self.i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            let Some(&e) = self.s.get(self.i) else { return Err("bad escape".into()) };
                            self.i += 1;
                            match e {
                                b'n' => out.push(b'\n'),
                                b't' => out.push(b'\t'),
                                b'\\' => out.push(b'\\'),
                                b'"' => out.push(b'"'),
                                other => {
                                    out.push(b'\\');
                                    out.push(other);
                                }
                            }
                        }
                        _ => out.push(c),
                    }
                }
                Ok(Some(Tok::Str(String::from_utf8_lossy(&out).into_owned())))
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len() && !self.s[self.i].is_ascii_whitespace() && !matches!(self.s[self.i], b'{' | b'}' | b'"') {
                    self.i += 1;
                }
                Ok(Some(Tok::Str(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())))
            }
        }
    }
    fn skip_conditional(&mut self) {
        // Optional platform conditionals like [$WIN32] after a value.
        self.skip_ws();
        if self.s.get(self.i) == Some(&b'[') {
            while self.i < self.s.len() && self.s[self.i] != b']' {
                self.i += 1;
            }
            self.i += 1;
        }
    }
    fn object(&mut self, top: bool) -> Result<Vec<(String, Node)>, String> {
        let mut out = Vec::new();
        loop {
            match self.next()? {
                None if top => return Ok(out),
                None => return Err("unexpected end of file".into()),
                Some(Tok::Close) if !top => return Ok(out),
                Some(Tok::Close) => return Err("unexpected }".into()),
                Some(Tok::Open) => return Err("unexpected {".into()),
                Some(Tok::Str(key)) => match self.next()? {
                    Some(Tok::Open) => out.push((key, Node::Obj(self.object(false)?))),
                    Some(Tok::Str(v)) => {
                        self.skip_conditional();
                        out.push((key, Node::Str(v)))
                    }
                    _ => return Err(format!("missing value for key")),
                },
            }
        }
    }
}

/// Parses a document into a root object node.
pub fn parse(text: &str) -> Result<Node, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = P { s: text.as_bytes(), i: 0 };
    Ok(Node::Obj(p.object(true)?))
}

fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
}

fn write_obj(entries: &[(String, Node)], depth: usize, out: &mut String) {
    for (k, n) in entries {
        for _ in 0..depth {
            out.push('\t');
        }
        out.push('"');
        esc(k, out);
        out.push('"');
        match n {
            Node::Str(v) => {
                out.push_str("\t\t\"");
                esc(v, out);
                out.push_str("\"\n");
            }
            Node::Obj(children) => {
                out.push('\n');
                for _ in 0..depth {
                    out.push('\t');
                }
                out.push_str("{\n");
                write_obj(children, depth + 1, out);
                for _ in 0..depth {
                    out.push('\t');
                }
                out.push_str("}\n");
            }
        }
    }
}

/// Serializes in Steam's own layout (tabs, `"key"\t\t"value"`).
pub fn write(root: &Node) -> String {
    let mut out = String::new();
    write_obj(root.entries(), 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\"users\"\n{\n\t\"76561190000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"alpha\"\n\t\t\"PersonaName\"\t\t\"Quote \\\"Q\\\" back\\\\slash\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t}\n\t\"76561190000000002\"\n\t{\n\t\t\"AccountName\"\t\t\"beta\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n}\n";

    #[test]
    fn roundtrip_is_byte_identical() {
        let n = parse(SAMPLE).unwrap();
        assert_eq!(write(&n), SAMPLE);
    }

    #[test]
    fn escapes_and_lookup() {
        let n = parse(SAMPLE).unwrap();
        let users = n.get("users").unwrap();
        let a = users.get("76561190000000001").unwrap();
        assert_eq!(a.str("accountname"), Some("alpha"));
        assert_eq!(a.str("PersonaName"), Some("Quote \"Q\" back\\slash"));
    }

    #[test]
    fn set_preserves_order_and_spelling() {
        let mut n = parse(SAMPLE).unwrap();
        let u = n.get_mut("users").unwrap().get_mut("76561190000000002").unwrap();
        u.set("mostrecent", "1");
        u.set("AllowAutoLogin", "1");
        let keys: Vec<_> = u.entries().iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["AccountName", "MostRecent", "AllowAutoLogin"]);
    }

    #[test]
    fn comments_unquoted_and_conditionals() {
        let n = parse("// c\n\"a\" { key value [$WIN32]\n \"b\" \"c\" }").unwrap();
        assert_eq!(n.get("a").unwrap().str("key"), Some("value"));
        assert_eq!(n.get("a").unwrap().str("b"), Some("c"));
    }

    #[test]
    fn malformed_is_error_not_panic() {
        assert!(parse("\"a\" {").is_err());
        assert!(parse("\"a\" \"unterminated").is_err());
        assert!(parse("}").is_err());
    }
}
