//! A small XML reader and writer for the interchange formats (FCPXML, Premiere's xmeml):
//! elements, attributes, text and the standard entities. Comments, processing instructions and
//! the DOCTYPE are skipped; CDATA is text.
use std::fmt::Write as _;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    pub fn new(name: &str) -> Node {
        Node { name: name.into(), ..Default::default() }
    }
    pub fn attr(mut self, k: &str, v: impl ToString) -> Node {
        self.attrs.push((k.into(), v.to_string()));
        self
    }
    pub fn child(mut self, c: Node) -> Node {
        self.children.push(c);
        self
    }
    pub fn push(&mut self, c: Node) {
        self.children.push(c);
    }
    /// An element holding only text.
    pub fn text(name: &str, t: impl ToString) -> Node {
        Node { name: name.into(), text: t.to_string(), ..Default::default() }
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    pub fn first(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
    /// The trimmed text of the first child called `name`.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.first(name).map(|c| c.text.trim())
    }
    /// Every element below this one, depth first.
    pub fn descendants(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut stack: Vec<&Node> = self.children.iter().rev().collect();
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(n.children.iter().rev());
        }
        out
    }
    /// Write the element, indented.
    pub fn write(&self, out: &mut String, depth: usize) {
        let pad = "  ".repeat(depth);
        let _ = write!(out, "{pad}<{}", self.name);
        for (k, v) in &self.attrs {
            let _ = write!(out, " {k}=\"{}\"", escape(v));
        }
        if self.children.is_empty() && self.text.is_empty() {
            out.push_str("/>\n");
        } else if self.children.is_empty() {
            let _ = writeln!(out, ">{}</{}>", escape(&self.text), self.name);
        } else {
            out.push_str(">\n");
            for c in &self.children {
                c.write(out, depth + 1);
            }
            let _ = writeln!(out, "{pad}</{}>", self.name);
        }
    }
}

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            '\n' => o.push_str("&#10;"),
            c => o.push(c),
        }
    }
    o
}

fn unescape(s: &str) -> Result<String, String> {
    let mut o = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        o.push_str(&rest[..i]);
        let end = rest[i..].find(';').ok_or("an unfinished & in the text")? + i;
        let name = &rest[i + 1..end];
        let c = match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32).ok_or("a bad character reference")?,
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32).ok_or("a bad character reference")?,
            _ => return Err(format!("the unknown entity &{name};")),
        };
        o.push(c);
        rest = &rest[end + 1..];
    }
    o.push_str(rest);
    Ok(o)
}

/// Read a document's root element.
pub fn parse(doc: &str) -> Result<Node, String> {
    let s = doc.trim_start_matches('\u{feff}');
    let b = s.as_bytes();
    let mut i = 0;
    let mut stack: Vec<Node> = vec![Node::new("#document")];
    while i < b.len() {
        if b[i] != b'<' {
            let end = s[i..].find('<').map(|e| e + i).unwrap_or(b.len());
            let text = unescape(&s[i..end])?;
            // Whitespace between elements is layout, not text.
            if let Some(top) = stack.last_mut()
                && !text.trim().is_empty()
            {
                top.text.push_str(&text);
            }
            i = end;
            continue;
        }
        let rest = &s[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").ok_or("an unfinished comment")? + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>").ok_or("unfinished CDATA")?;
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&rest[9..end]);
            }
            i += end + 3;
        } else if rest.starts_with("<?") {
            i += rest.find("?>").ok_or("an unfinished declaration")? + 2;
        } else if rest.starts_with("<!") {
            // A DOCTYPE, possibly with an internal subset.
            let mut depth = 0;
            let mut j = 0;
            for (k, c) in rest.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    '>' if depth == 0 => {
                        j = k;
                        break;
                    }
                    _ => {}
                }
            }
            if j == 0 {
                return Err("an unfinished DOCTYPE".into());
            }
            i += j + 1;
        } else if let Some(close) = rest.strip_prefix("</") {
            let end = close.find('>').ok_or("an unfinished end tag")?;
            let name = close[..end].trim();
            let node = stack.pop().ok_or("an end tag without a start")?;
            if node.name != name {
                return Err(format!("</{name}> closes <{}>", node.name));
            }
            stack.last_mut().ok_or("an end tag without a start")?.children.push(node);
            i += end + 3;
        } else {
            // A start tag: find its end outside quoted attribute values.
            let mut quote = None;
            let mut end = None;
            for (k, c) in rest.char_indices().skip(1) {
                match (quote, c) {
                    (None, '"' | '\'') => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    (None, '>') => {
                        end = Some(k);
                        break;
                    }
                    _ => {}
                }
            }
            let end = end.ok_or("an unfinished start tag")?;
            let inner = &rest[1..end];
            let empty = inner.ends_with('/');
            let inner = inner.trim_end_matches('/');
            let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
            let mut node = Node::new(&inner[..name_end]);
            let mut a = inner[name_end..].trim();
            while !a.is_empty() {
                let eq = a.find('=').ok_or("an attribute without a value")?;
                let key = a[..eq].trim().to_owned();
                let v = a[eq + 1..].trim_start();
                let q = v.chars().next().ok_or("an attribute without a value")?;
                if q != '"' && q != '\'' {
                    return Err("an attribute value without quotes".into());
                }
                let close = v[1..].find(q).ok_or("an unfinished attribute value")? + 1;
                node.attrs.push((key, unescape(&v[1..close])?));
                a = v[close + 1..].trim_start();
            }
            if empty {
                stack.last_mut().ok_or("no document")?.children.push(node);
            } else {
                stack.push(node);
            }
            i += end + 1;
        }
    }
    if stack.len() != 1 {
        return Err(format!("<{}> is never closed", stack.last().map(|n| n.name.as_str()).unwrap_or("?")));
    }
    let doc = stack.pop().unwrap();
    doc.children.into_iter().next().ok_or_else(|| "no root element".to_owned())
}

/// A document with its declaration and DOCTYPE.
pub fn document(root: &Node, doctype: &str) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(s, "<!DOCTYPE {doctype}>");
    root.write(&mut s, 0);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_and_real_world_shapes() {
        let root = Node::new("a").attr("x", "1 & \"2\"").child(Node::text("b", "<hi> & 'yo'\nthere")).child(Node::new("c").attr("k", "v"));
        let doc = document(&root, "a");
        assert_eq!(parse(&doc).unwrap(), root);
        let real = "\u{feff}<?xml version=\"1.0\"?>\n<!DOCTYPE xmeml>\n<!-- c --><r a='1'><![CDATA[x<y]]><e/>&#65;&#x42;</r>";
        let r = parse(real).unwrap();
        assert_eq!((r.name.as_str(), r.get("a"), r.text.as_str(), r.children.len()), ("r", Some("1"), "x<yAB", 1));
        assert!(parse("<a><b></a>").is_err());
        assert!(parse("<a>").is_err());
        assert!(parse("<a>&nope;</a>").is_err());
    }
}
