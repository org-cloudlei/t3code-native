//! `documentPreviewXml`: OpenDocument and EPUB XML as a plain tree, element names written with
//! the web's prefixes for the namespaces they use (`text:p`, `draw:frame`, plain XHTML names),
//! with its limits on size, depth and node count. A document type is allowed; entity
//! declarations are not.

const MAX_SOURCE: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 100;
const MAX_NODES: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct XmlNode {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
    pub text: String,
}

impl XmlNode {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn prefix(uri: &str) -> Option<&'static str> {
    Some(match uri {
        "urn:oasis:names:tc:opendocument:xmlns:office:1.0" => "office",
        "urn:oasis:names:tc:opendocument:xmlns:style:1.0" => "style",
        "urn:oasis:names:tc:opendocument:xmlns:table:1.0" => "table",
        "urn:oasis:names:tc:opendocument:xmlns:text:1.0" => "text",
        "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" => "draw",
        "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" => "svg",
        "urn:oasis:names:tc:opendocument:xmlns:presentation:1.0" => "presentation",
        "http://openoffice.org/2010/draw" => "drawooo",
        "http://www.w3.org/1999/xlink" => "xlink",
        "http://www.w3.org/1999/xhtml"
        | "http://www.idpf.org/2007/opf"
        | "http://www.daisy.org/z3986/2005/ncx/"
        | "urn:oasis:names:tc:opendocument:xmlns:container" => "",
        "http://www.w3.org/2000/svg" => "svg",
        "http://www.w3.org/1998/Math/MathML" => "math",
        "http://www.w3.org/ns/SMIL" => "smil",
        "http://www.w3.org/ns/ttml" | "http://www.w3.org/2006/04/ttaf1" => "ttml",
        "http://www.idpf.org/2007/ops" => "epub",
        "http://www.w3.org/XML/1998/namespace" => "xml",
        "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" => "manifest",
        "urn:oasis:names:tc:opendocument:xmlns:meta:1.0" => "meta",
        "http://purl.org/dc/elements/1.1/" => "dc",
        _ => return None,
    })
}

fn expanded(uri: Option<&str>, local: &str) -> String {
    match uri {
        None | Some("") => local.to_owned(),
        Some(uri) => match prefix(uri) {
            Some("") => local.to_owned(),
            Some(prefix) => format!("{prefix}:{local}"),
            None => format!("{{{uri}}}{local}"),
        },
    }
}

/// HTML parsed by the browser's rules (parse5's tag soup recovery), as the same tree a
/// well-formed chapter makes: SVG and MathML names keep their prefixes.
pub fn html_tree(source: &str) -> XmlNode {
    use html5ever::tendril::TendrilSink;
    use markup5ever_rcdom::{Handle, NodeData, RcDom};
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(source);
    fn convert(node: &Handle, depth: usize, count: &mut usize) -> Option<XmlNode> {
        *count += 1;
        if depth > MAX_DEPTH || *count > MAX_NODES {
            return None;
        }
        match &node.data {
            NodeData::Text { contents } => Some(XmlNode { name: "#text".into(), text: contents.borrow().to_string(), ..XmlNode::default() }),
            NodeData::Element { name, attrs, .. } => {
                let local = name.local.to_string();
                let prefix = match &*name.ns {
                    "http://www.w3.org/2000/svg" => "svg:",
                    "http://www.w3.org/1998/Math/MathML" => "math:",
                    _ => "",
                };
                let local = if local == "fedropshadow" { "feDropShadow".to_owned() } else { local };
                Some(XmlNode {
                    name: format!("{prefix}{local}"),
                    attrs: attrs
                        .borrow()
                        .iter()
                        .map(|attr| {
                            let prefix = attr.name.prefix.as_ref().map(|p| format!("{p}:")).unwrap_or_default();
                            (format!("{prefix}{}", attr.name.local), attr.value.to_string())
                        })
                        .collect(),
                    children: node.children.borrow().iter().filter_map(|child| convert(child, depth + 1, count)).collect(),
                    text: String::new(),
                })
            }
            _ => None,
        }
    }
    let mut count = 0;
    XmlNode {
        name: "root".into(),
        children: dom.document.children.borrow().iter().filter_map(|child| convert(child, 0, &mut count)).collect(),
        ..XmlNode::default()
    }
}

/// `parseXml`.
pub fn parse(source: &str) -> Result<XmlNode, &'static str> {
    if source.len() > MAX_SOURCE || source.contains("<!ENTITY") || source.contains("<!entity") {
        return Err("This document contains invalid or unsupported XML.");
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: (MAX_NODES * 2) as u32,
        ..roxmltree::ParsingOptions::default()
    };
    let document = roxmltree::Document::parse_with_options(source, options)
        .map_err(|_| "This document contains invalid or unsupported XML.")?;
    let mut count = 0usize;
    fn convert(node: roxmltree::Node, depth: usize, count: &mut usize) -> Result<XmlNode, &'static str> {
        if depth > MAX_DEPTH {
            return Err("This document is nested too deeply to preview.");
        }
        *count += 1;
        if *count > MAX_NODES {
            return Err("This document has too much content to preview.");
        }
        if node.is_text() {
            return Ok(XmlNode {
                name: "#text".into(),
                text: node.text().unwrap_or_default().to_owned(),
                ..XmlNode::default()
            });
        }
        let tag = node.tag_name();
        let attrs = node
            .attributes()
            .map(|attr| (expanded(attr.namespace(), attr.name()), attr.value().to_owned()))
            .collect();
        let mut children = Vec::new();
        for child in node.children().filter(|c| c.is_element() || c.is_text()) {
            children.push(convert(child, depth + 1, count)?);
        }
        Ok(XmlNode {
            name: expanded(tag.namespace(), tag.name()),
            attrs,
            children,
            text: String::new(),
        })
    }
    let root = convert(document.root_element(), 0, &mut count)?;
    Ok(XmlNode {
        name: "root".into(),
        children: vec![root],
        ..XmlNode::default()
    })
}

/// Decodes a part as UTF-8, or UTF-16 by its byte order mark (`officeXmlDecoder`).
pub fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding.decode_with_bom_removal(bytes).0.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// `find`: every descendant named `name` (or `*:name` for an unprefixed one), not looking
/// inside `skip` or inside a match.
pub fn find<'a>(node: &'a XmlNode, name: &str, skip: Option<&str>) -> Vec<&'a XmlNode> {
    let mut out = Vec::new();
    fn walk<'a>(node: &'a XmlNode, name: &str, skip: Option<&str>, out: &mut Vec<&'a XmlNode>) {
        for child in &node.children {
            if Some(child.name.as_str()) == skip {
                continue;
            }
            let matches = child.name == name
                || (!name.contains(':') && child.name.ends_with(&format!(":{name}")));
            if matches {
                out.push(child);
            } else {
                walk(child, name, skip, out);
            }
        }
    }
    walk(node, name, skip, &mut out);
    out
}

/// `repeat`: a repetition count in `1..=max`.
pub fn repeat(value: Option<&str>, max: usize) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
        .min(max)
}

/// `text`: the node's text, with OpenDocument's spaces, tabs and line breaks.
pub fn text(node: &XmlNode) -> String {
    match node.name.as_str() {
        "office:annotation" => String::new(),
        "text:s" => " ".repeat(repeat(node.attr("text:c"), 100)),
        "text:tab" => "\t".into(),
        "text:line-break" => "\n".into(),
        "#text" => node.text.clone(),
        _ => node.children.iter().map(text).collect(),
    }
}

/// `escape`.
pub fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::{find, parse, text};

    #[test]
    fn names_take_the_web_prefixes() {
        let root = parse(
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><text:p>a<text:s text:c="2"/>b<text:tab/>c</text:p></office:body></office:document-content>"#,
        )
        .unwrap();
        let paragraphs = find(&root, "text:p", None);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(text(paragraphs[0]), "a  b\tc");
        assert_eq!(find(&root, "p", None).len(), 1);
        assert!(parse("<!DOCTYPE x [<!ENTITY a \"b\">]><x>&a;</x>").is_err());
        assert!(parse("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body/></html>").unwrap().children[0].name == "html");
    }
}
