//! A small order-preserving XML DOM for `.kdenlive` files.
//!
//! Project files contain many opaque Kdenlive/MLT properties. Re-serialising
//! from a typed subset would silently drop data, so the codec keeps a full DOM
//! and lets typed code touch only the nodes it understands.

use crate::error::ProjectError;
use roxmltree::{Document, Node, NodeType};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDocument {
    /// Original XML declaration including `<?xml ... ?>`, if present.
    pub declaration: Option<String>,
    pub prolog: Vec<XmlNode>,
    pub root: XmlElement,
    pub epilog: Vec<XmlNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
    Comment(String),
    ProcessingInstruction { target: String, value: String },
}

impl XmlDocument {
    pub fn parse(input: &str) -> Result<Self, ProjectError> {
        let parsed = Document::parse(input).map_err(|e| ProjectError::Xml(e.to_string()))?;
        let root_node = parsed.root();

        let mut root: Option<XmlElement> = None;
        let mut prolog = Vec::new();
        let mut epilog = Vec::new();

        for child in root_node.children() {
            match child.node_type() {
                NodeType::Element => {
                    if root.is_none() {
                        root = Some(convert_element(child));
                    }
                }
                _ => {
                    if let Some(node) = convert_node(child) {
                        if matches!(node, XmlNode::Text(ref t) if t.trim().is_empty()) {
                            continue;
                        }
                        if root.is_some() {
                            epilog.push(node);
                        } else {
                            prolog.push(node);
                        }
                    }
                }
            }
        }

        let root = root.ok_or(ProjectError::MissingRoot)?;
        Ok(Self {
            declaration: extract_declaration(input),
            prolog,
            root,
            epilog,
        })
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        if let Some(decl) = &self.declaration {
            out.push_str(decl);
        } else {
            out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
        }
        out.push('\n');
        for node in &self.prolog {
            write_top_node(node, &mut out);
        }
        write_element_block(&self.root, 0, &mut out);
        for node in &self.epilog {
            write_top_node(node, &mut out);
        }
        out
    }

    pub fn root_name(&self) -> &str {
        &self.root.name
    }
}

impl XmlElement {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn set_attr(&mut self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into();
        let value = value.into();
        if let Some((_, existing)) = self.attrs.iter_mut().find(|(key, _)| *key == name) {
            *existing = value;
        } else {
            self.attrs.push((name, value));
        }
    }

    pub fn remove_attr(&mut self, name: &str) -> Option<String> {
        let index = self.attrs.iter().position(|(key, _)| key == name)?;
        Some(self.attrs.remove(index).1)
    }

    pub fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|node| match node {
            XmlNode::Element(el) => Some(el),
            _ => None,
        })
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlElement> + 'a {
        self.child_elements().filter(move |el| el.name == name)
    }

    pub fn child(&self, name: &str) -> Option<&XmlElement> {
        self.child_elements().find(|el| el.name == name)
    }

    /// Text directly inside this element (entity-decoded, concatenated).
    pub fn text(&self) -> String {
        let mut out = String::new();
        for child in &self.children {
            if let XmlNode::Text(text) = child {
                out.push_str(text);
            }
        }
        out
    }

    pub fn push_element(&mut self, element: XmlElement) {
        self.children.push(XmlNode::Element(element));
    }

    /// Value of a direct `<property name="...">` child.
    pub fn property(&self, name: &str) -> Option<&str> {
        // Cannot return a slice from the concatenated `text()` helper, so scan
        // the common single-text-node case and fall back to a leaked-free
        // accessor only when callers use `property_owned`.
        let prop = self
            .children_named("property")
            .find(|el| el.attr("name") == Some(name))?;
        match prop.children.as_slice() {
            [] => Some(""),
            [XmlNode::Text(text)] => Some(text.as_str()),
            _ => None,
        }
    }

    /// Owned variant that also handles multi-node text content.
    pub fn property_owned(&self, name: &str) -> Option<String> {
        let prop = self
            .children_named("property")
            .find(|el| el.attr("name") == Some(name))?;
        Some(prop.text())
    }

    /// Set an existing property in place or append a new one.
    pub fn set_property(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some(node) = self.children.iter_mut().find(|node| {
            matches!(
                node,
                XmlNode::Element(el)
                    if el.name == "property" && el.attr("name") == Some(name)
            )
        }) {
            if let XmlNode::Element(el) = node {
                el.children = vec![XmlNode::Text(value)];
            }
            return;
        }
        let mut el = XmlElement::new("property");
        el.set_attr("name", name);
        if !value.is_empty() {
            el.children.push(XmlNode::Text(value));
        }
        self.push_element(el);
    }

    pub fn remove_property(&mut self, name: &str) -> Option<String> {
        let index = self.children.iter().position(|node| {
            matches!(
                node,
                XmlNode::Element(el)
                    if el.name == "property" && el.attr("name") == Some(name)
            )
        })?;
        match self.children.remove(index) {
            XmlNode::Element(el) => Some(el.text()),
            _ => None,
        }
    }
}

fn convert_element(node: Node<'_, '_>) -> XmlElement {
    let attrs = node
        .attributes()
        .map(|attr| (attr.name().to_string(), attr.value().to_string()))
        .collect();
    let children = node.children().filter_map(convert_node).collect();
    XmlElement {
        name: node.tag_name().name().to_string(),
        attrs,
        children,
    }
}

fn convert_node(node: Node<'_, '_>) -> Option<XmlNode> {
    match node.node_type() {
        NodeType::Element => Some(XmlNode::Element(convert_element(node))),
        NodeType::Text => Some(XmlNode::Text(node.text().unwrap_or("").to_string())),
        NodeType::Comment => Some(XmlNode::Comment(node.text().unwrap_or("").to_string())),
        NodeType::PI => node.pi().map(|pi| XmlNode::ProcessingInstruction {
            target: pi.target.to_string(),
            value: pi.value.unwrap_or("").to_string(),
        }),
        NodeType::Root => None,
    }
}

fn extract_declaration(input: &str) -> Option<String> {
    let trimmed = input.trim_start_matches('\u{feff}').trim_start();
    if !trimmed.starts_with("<?xml") {
        return None;
    }
    let end = trimmed.find("?>")? + 2;
    Some(trimmed[..end].to_string())
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(ch),
        }
    }
    out
}

fn write_open_tag(el: &XmlElement, out: &mut String, self_closing: bool) {
    out.push('<');
    out.push_str(&el.name);
    for (key, value) in &el.attrs {
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        out.push_str(&escape_attr(value));
        out.push('"');
    }
    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
}

fn write_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn inline_text(el: &XmlElement) -> Option<String> {
    let mut text = String::new();
    for child in &el.children {
        match child {
            XmlNode::Text(t) => text.push_str(t),
            _ => return None,
        }
    }
    Some(text)
}

fn write_element_block(el: &XmlElement, indent: usize, out: &mut String) {
    write_indent(out, indent);
    if let Some(text) = inline_text(el) {
        if text.is_empty() {
            write_open_tag(el, out, true);
        } else {
            write_open_tag(el, out, false);
            out.push_str(&escape_text(&text));
            out.push_str("</");
            out.push_str(&el.name);
            out.push('>');
        }
        out.push('\n');
        return;
    }

    write_open_tag(el, out, false);
    out.push('\n');
    for child in &el.children {
        match child {
            XmlNode::Element(child_el) => write_element_block(child_el, indent + 1, out),
            XmlNode::Text(text) => {
                if !text.trim().is_empty() {
                    write_indent(out, indent + 1);
                    out.push_str(&escape_text(text));
                    out.push('\n');
                }
            }
            XmlNode::Comment(text) => {
                write_indent(out, indent + 1);
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->\n");
            }
            XmlNode::ProcessingInstruction { target, value } => {
                write_indent(out, indent + 1);
                out.push_str("<?");
                out.push_str(target);
                if !value.is_empty() {
                    out.push(' ');
                    out.push_str(value);
                }
                out.push_str("?>\n");
            }
        }
    }
    write_indent(out, indent);
    out.push_str("</");
    out.push_str(&el.name);
    out.push_str(">\n");
}

fn write_top_node(node: &XmlNode, out: &mut String) {
    match node {
        XmlNode::Element(el) => write_element_block(el, 0, out),
        XmlNode::Comment(text) => {
            out.push_str("<!--");
            out.push_str(text);
            out.push_str("-->\n");
        }
        XmlNode::ProcessingInstruction { target, value } => {
            out.push_str("<?");
            out.push_str(target);
            if !value.is_empty() {
                out.push(' ');
                out.push_str(value);
            }
            out.push_str("?>\n");
        }
        XmlNode::Text(text) => {
            if !text.trim().is_empty() {
                out.push_str(&escape_text(text));
                out.push('\n');
            }
        }
    }
}

/// Formatting-independent canonical form used to verify semantic round trips.
/// Ignores XML declaration, indentation between elements, and attribute order.
pub fn canonicalize(input: &str) -> Result<String, ProjectError> {
    let doc = XmlDocument::parse(input)?;
    let mut out = String::new();
    canonical_element(&doc.root, &mut out);
    Ok(out)
}

fn canonical_element(el: &XmlElement, out: &mut String) {
    out.push('<');
    out.push_str(&el.name);
    let mut attrs: Vec<&(String, String)> = el.attrs.iter().collect();
    attrs.sort_by(|a, b| a.0.cmp(&b.0));
    for (key, value) in attrs {
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        out.push_str(&escape_attr(value));
        out.push('"');
    }

    let has_structured_children = el.children.iter().any(|child| !matches!(child, XmlNode::Text(_)));
    if !has_structured_children {
        let text: String = el
            .children
            .iter()
            .filter_map(|child| match child {
                XmlNode::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        if text.is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            out.push_str(&escape_text(&text));
            out.push_str("</");
            out.push_str(&el.name);
            out.push('>');
        }
        return;
    }

    out.push('>');
    for child in &el.children {
        match child {
            XmlNode::Element(child_el) => canonical_element(child_el, out),
            XmlNode::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            XmlNode::ProcessingInstruction { target, value } => {
                out.push_str("<?");
                out.push_str(target);
                if !value.is_empty() {
                    out.push(' ');
                    out.push_str(value);
                }
                out.push_str("?>");
            }
            XmlNode::Text(text) => {
                if !text.trim().is_empty() {
                    out.push_str(&escape_text(text));
                }
            }
        }
    }
    out.push_str("</");
    out.push_str(&el.name);
    out.push('>');
}

#[derive(Debug, Clone)]
pub struct RoundTrip {
    pub xml: String,
    pub canonical_equal: bool,
}

/// Parse, reserialise, and prove the result is semantically identical.
pub fn roundtrip(input: &str) -> Result<RoundTrip, ProjectError> {
    let before = canonicalize(input)?;
    let doc = XmlDocument::parse(input)?;
    let xml = doc.serialize();
    let after = canonicalize(&xml)?;
    Ok(RoundTrip {
        canonical_equal: before == after,
        xml,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version='1.0' encoding='utf-8'?>
<mlt LC_NUMERIC="C" version="7.7.0" root="/tmp/x">
 <!-- keep me -->
 <profile width="1920" height="1080" frame_rate_num="25" frame_rate_den="1"/>
 <playlist id="main_bin">
  <property name="notes">line 1 &amp; line &lt;2&gt;
second line</property>
  <property name="kdenlive:empty"/>
  <entry producer="p0" in="00:00:00.000" out="00:00:01.000"><property name="x">y</property></entry>
 </playlist>
 <unknown foo="bar"><nested a="1"/></unknown>
</mlt>"#;

    #[test]
    fn roundtrip_is_semantically_identical() {
        let result = roundtrip(SAMPLE).unwrap();
        assert!(result.canonical_equal);
        let doc = XmlDocument::parse(&result.xml).unwrap();
        assert_eq!(doc.root_name(), "mlt");
        assert_eq!(doc.root.attr("version"), Some("7.7.0"));
        assert_eq!(doc.root.child("unknown").unwrap().attr("foo"), Some("bar"));
        let bin = doc.root.child("playlist").unwrap();
        assert_eq!(bin.property("notes").unwrap(), "line 1 & line <2>\nsecond line");
        assert_eq!(bin.property("kdenlive:empty"), Some(""));
        assert!(bin.property("missing").is_none());
    }

    #[test]
    fn canonical_form_ignores_formatting_and_attr_order() {
        let a = "<a x=\"1\" y=\"2\"><b>hi</b></a>";
        let b = "<?xml version=\"1.0\"?>\n<a y=\"2\" x=\"1\">\n  <b>hi</b>\n</a>\n";
        assert_eq!(canonicalize(a).unwrap(), canonicalize(b).unwrap());
    }

    #[test]
    fn comments_are_preserved() {
        let result = roundtrip(SAMPLE).unwrap();
        assert!(result.xml.contains("<!-- keep me -->"));
    }

    #[test]
    fn property_edits_preserve_unknown_nodes() {
        let mut doc = XmlDocument::parse(SAMPLE).unwrap();
        doc.root.set_property("widevideo:id", "p-1");
        let xml = doc.serialize();
        let reparsed = XmlDocument::parse(&xml).unwrap();
        assert_eq!(reparsed.root.property("widevideo:id"), Some("p-1"));
        assert_eq!(reparsed.root.child("unknown").unwrap().attr("foo"), Some("bar"));
    }
}
