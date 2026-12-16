//! Minimal, structure-preserving edits of exported DXL text.
//!
//! Two primitives:
//! - [`Edits`]: byte-range replacements/insertions on the original text, so everything outside
//!   the edited ranges stays byte-for-byte identical.
//! - [`Elem`]: an owned copy of one small subtree (a field, a column) that can be modified and
//!   rendered back; used to rebuild exactly that element.
//!
//! Element and attribute names follow the Domino DXL DTD shipped with Notes
//! (`xmlschemas/domino_*.dtd`); content-model ordering is honoured when inserting children.

use std::ops::Range;

use crate::dxl::escape;
use crate::error::{DominoError, ErrorCode, Result};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

pub fn parse(dxl: &str) -> Result<roxmltree::Document<'_>> {
    roxmltree::Document::parse(dxl).map_err(|e| DominoError::new(ErrorCode::InvalidDxl, format!("cannot parse DXL: {e}")))
}

/// Non-overlapping replacements on a source text, applied together.
#[derive(Default)]
pub struct Edits {
    edits: Vec<(Range<usize>, String)>,
}

impl Edits {
    pub fn replace(&mut self, range: Range<usize>, text: impl Into<String>) {
        self.edits.push((range, text.into()));
    }

    pub fn insert(&mut self, at: usize, text: impl Into<String>) {
        self.edits.push((at..at, text.into()));
    }

    pub fn remove(&mut self, range: Range<usize>) {
        self.edits.push((range, String::new()));
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn apply(mut self, src: &str) -> Result<String> {
        self.edits.sort_by_key(|(r, _)| (r.start, r.end));
        for w in self.edits.windows(2) {
            if w[0].0.end > w[1].0.start {
                return Err(DominoError::internal("overlapping DXL edits"));
            }
        }
        let mut out = String::with_capacity(src.len() + 256);
        let mut pos = 0;
        for (r, t) in &self.edits {
            out.push_str(&src[pos..r.start]);
            out.push_str(t);
            pos = r.end;
        }
        out.push_str(&src[pos..]);
        Ok(out)
    }
}

/// Byte offset just after the `>` that ends the start tag of `node`.
pub fn start_tag_end(src: &str, node: roxmltree::Node) -> usize {
    let r = node.range();
    let bytes = src.as_bytes();
    let mut quote: Option<u8> = None;
    for i in r.start..r.end {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'\'' || b == b'"' => quote = Some(b),
            None if b == b'>' => return i + 1,
            None => {}
        }
    }
    r.end
}

/// Byte offset of the `</tag>` that closes `node` (its end when self-closing).
pub fn end_tag_start(src: &str, node: roxmltree::Node) -> usize {
    let r = node.range();
    let s = &src[r.clone()];
    if s.ends_with("/>") {
        return r.end;
    }
    r.start + s.rfind("</").unwrap_or(s.len())
}

fn attr_name(a: &roxmltree::Attribute) -> String {
    match a.namespace() {
        Some(XML_NS) => format!("xml:{}", a.name()),
        _ => a.name().to_string(),
    }
}

/// An owned, editable element subtree.
#[derive(Debug, Clone, PartialEq)]
pub struct Elem {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Elem(Elem),
}

impl Elem {
    pub fn new(name: &str) -> Self {
        Elem { name: name.into(), attrs: Vec::new(), children: Vec::new() }
    }

    pub fn with_attr(mut self, k: &str, v: impl Into<String>) -> Self {
        self.set_attr(k, Some(v.into()));
        self
    }

    pub fn with_text(mut self, t: impl Into<String>) -> Self {
        self.children.push(Part::Text(t.into()));
        self
    }

    pub fn with_child(mut self, c: Elem) -> Self {
        self.children.push(Part::Elem(c));
        self
    }

    pub fn from_node(node: roxmltree::Node) -> Self {
        let mut e = Elem::new(node.tag_name().name());
        e.attrs = node.attributes().map(|a| (attr_name(&a), a.value().to_string())).collect();
        for c in node.children() {
            if c.is_element() {
                e.children.push(Part::Elem(Elem::from_node(c)));
            } else if c.is_text() {
                e.children.push(Part::Text(c.text().unwrap_or("").to_string()));
            }
        }
        e
    }

    pub fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    /// Sets (Some) or removes (None) an attribute; existing attributes keep their position.
    pub fn set_attr(&mut self, k: &str, v: Option<String>) {
        match (self.attrs.iter().position(|(n, _)| n == k), v) {
            (Some(i), Some(v)) => self.attrs[i].1 = v,
            (Some(i), None) => {
                self.attrs.remove(i);
            }
            (None, Some(v)) => self.attrs.push((k.to_string(), v)),
            (None, None) => {}
        }
    }

    pub fn elems(&self) -> impl Iterator<Item = &Elem> {
        self.children.iter().filter_map(|p| if let Part::Elem(e) = p { Some(e) } else { None })
    }

    pub fn child(&self, name: &str) -> Option<&Elem> {
        self.elems().find(|e| e.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Elem> {
        self.children.iter_mut().find_map(|p| match p {
            Part::Elem(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    /// Concatenated text content of this element.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for p in &self.children {
            match p {
                Part::Text(t) => s.push_str(t),
                Part::Elem(e) => s.push_str(&e.text()),
            }
        }
        s
    }

    /// Removes child elements matching `pred`; returns how many.
    pub fn remove_children(&mut self, pred: impl Fn(&Elem) -> bool) -> usize {
        let before = self.children.len();
        self.children.retain(|p| !matches!(p, Part::Elem(e) if pred(e)));
        before - self.children.len()
    }

    /// Inserts `child` according to a content model given as ordered groups of element names:
    /// after the last existing child whose group is at or before the child's group.
    pub fn insert_ordered(&mut self, child: Elem, order: &[&[&str]]) {
        let group = |n: &str| order.iter().position(|g| g.contains(&n));
        let target = group(&child.name).unwrap_or(order.len());
        let mut at = 0;
        for (i, p) in self.children.iter().enumerate() {
            if let Part::Elem(e) = p {
                match group(&e.name) {
                    Some(g) if g <= target => at = i + 1,
                    None => at = i + 1,
                    _ => {}
                }
            }
        }
        self.children.insert(at, Part::Elem(child));
    }

    /// Replaces the element named `name` matching `pred`, or inserts it in content-model order.
    pub fn upsert(&mut self, child: Elem, pred: impl Fn(&Elem) -> bool, order: &[&[&str]]) {
        if let Some(slot) = self.children.iter_mut().find_map(|p| match p {
            Part::Elem(e) if e.name == child.name && pred(e) => Some(e),
            _ => None,
        }) {
            *slot = child;
        } else {
            self.insert_ordered(child, order);
        }
    }

    pub fn render(&self) -> String {
        let mut s = String::new();
        self.render_into(&mut s);
        s
    }

    fn render_into(&self, s: &mut String) {
        s.push('<');
        s.push_str(&self.name);
        for (k, v) in &self.attrs {
            s.push(' ');
            s.push_str(k);
            s.push_str("='");
            s.push_str(&escape(v));
            s.push('\'');
        }
        if self.children.is_empty() {
            s.push_str("/>");
            return;
        }
        s.push('>');
        for p in &self.children {
            match p {
                Part::Text(t) => s.push_str(&escape_text(t)),
                Part::Elem(e) => e.render_into(s),
            }
        }
        s.push_str("</");
        s.push_str(&self.name);
        s.push('>');
    }
}

/// Escapes character data (quotes are left as is, like the DXL exporter).
pub fn escape_text(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for c in t.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// `<code event='..'><formula|lotusscript|javascript>text</..></code>`.
pub fn code(event: &str, language: &str, text: &str) -> Elem {
    Elem::new("code").with_attr("event", event).with_child(Elem::new(language).with_text(text))
}

/// The code language child (formula, lotusscript, javascript, ...) of a `<code>` element.
pub fn code_language(c: &Elem) -> Option<&Elem> {
    c.elems().find(|e| matches!(e.name.as_str(), "formula" | "lotusscript" | "javascript" | "java" | "simpleaction"))
}

/// Byte offset at which a new `child_name` child of `parent` belongs under the content model
/// `order` (ordered groups of element names). Elements not named in the model are treated as
/// part of the group of the known element before them.
pub fn insertion_point(src: &str, parent: roxmltree::Node, child_name: &str, order: &[&[&str]]) -> usize {
    let group = |n: &str| order.iter().position(|g| g.contains(&n));
    let target = group(child_name).unwrap_or(order.len());
    let mut at = start_tag_end(src, parent);
    let mut current = 0usize;
    for c in parent.children().filter(|c| c.is_element()) {
        if let Some(g) = group(c.tag_name().name()) {
            current = g;
        }
        if current <= target {
            at = c.range().end;
        }
    }
    at
}

/// Content models used when inserting (from the DXL DTD).
pub mod order {
    pub const PROLOG: &[&str] = &["noteinfo", "updatedby", "revisions", "wassignedby", "textproperties"];
    /// <form>/<subform>/<page>: prolog, globals?, code*, actionbar?, background?, body, item*.
    pub const FORM: &[&[&str]] = &[PROLOG, &["globals"], &["code"], &["actionbar"], &["background"], &["body"], &["item"]];
    /// <view>/<folder>: prolog, globals?, code*, actionbar?, (column|sharedcolumnref)*, viewbackground?, ...
    pub const VIEW: &[&[&str]] = &[PROLOG, &["globals"], &["code"], &["actionbar"], &["column", "sharedcolumnref"], &["viewbackground"], &["queryviewformat"], &["calendarformat"], &["item"]];
    /// <field>: keywords?, datetimeformat?, numberformat?, code*.
    pub const FIELD: &[&[&str]] = &[&["keywords"], &["datetimeformat"], &["numberformat"], &["code"]];
    /// <column>: font?, columnheader?, datetimeformat?, numberformat?, columnnamesformat?, code*, twistieimage?.
    pub const COLUMN: &[&[&str]] = &[&["font"], &["columnheader"], &["datetimeformat"], &["numberformat"], &["columnnamesformat"], &["code"], &["twistieimage"]];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_apply() {
        let mut e = Edits::default();
        e.replace(1..2, "X");
        e.insert(0, "<");
        e.remove(3..4);
        assert_eq!(e.apply("abcd").unwrap(), "<aXc");
        let mut bad = Edits::default();
        bad.replace(0..2, "");
        bad.replace(1..3, "");
        assert!(bad.apply("abcd").is_err());
    }

    #[test]
    fn elem_round_trip_and_edit() {
        let src = "<form xmlns='http://www.lotus.com/dxl'><field name='A' type='text' kind='editable'><code event='defaultvalue'><formula>\"x &amp; y\"</formula></code></field></form>";
        let doc = parse(src).unwrap();
        let f = doc.descendants().find(|n| n.has_tag_name("field")).unwrap();
        let mut e = Elem::from_node(f);
        assert_eq!(e.render(), "<field name='A' type='text' kind='editable'><code event='defaultvalue'><formula>\"x &amp; y\"</formula></code></field>");
        e.set_attr("kind", Some("computed".into()));
        e.set_attr("allowmultivalues", Some("true".into()));
        e.upsert(code("value", "formula", "@Now"), |c| c.attr("event") == Some("value"), order::FIELD);
        e.remove_children(|c| c.name == "code" && c.attr("event") == Some("defaultvalue"));
        assert_eq!(e.render(), "<field name='A' type='text' kind='computed' allowmultivalues='true'><code event='value'><formula>@Now</formula></code></field>");
        // keywords go before code
        e.insert_ordered(Elem::new("keywords").with_attr("ui", "checkbox"), order::FIELD);
        assert!(e.render().contains("<keywords ui='checkbox'/><code"));
        let start = start_tag_end(src, f);
        assert_eq!(&src[f.range().start..start], "<field name='A' type='text' kind='editable'>");
        assert_eq!(&src[end_tag_start(src, f)..f.range().end], "</field>");
    }

    #[test]
    fn insertion_points() {
        let src = "<view xmlns='x'><noteinfo/><code event='selection'><formula>SELECT @All</formula></code><column itemname='a'/><column itemname='b'/><item name='$X'/></view>";
        let doc = parse(src).unwrap();
        let root = doc.root_element();
        let at = insertion_point(src, root, "column", order::VIEW);
        assert_eq!(&src[..at], "<view xmlns='x'><noteinfo/><code event='selection'><formula>SELECT @All</formula></code><column itemname='a'/><column itemname='b'/>");
        let at = insertion_point(src, root, "code", order::VIEW);
        assert!(src[..at].ends_with("</code>"));
        let src2 = "<form xmlns='x'><noteinfo/><body><richtext/></body></form>";
        let doc2 = parse(src2).unwrap();
        let at = insertion_point(src2, doc2.root_element(), "code", order::FORM);
        assert_eq!(&src2[..at], "<form xmlns='x'><noteinfo/>");
    }
}
