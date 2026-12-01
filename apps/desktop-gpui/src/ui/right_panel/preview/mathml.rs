//! MathML as TeX, for the formula renderer chat math draws with: the presentation elements a
//! book's equations use, each as the TeX construct that typesets the same way.

use super::xml::XmlNode;

fn local(node: &XmlNode) -> &str {
    super::epub_doc::tag(node)
}

fn elements(node: &XmlNode) -> Vec<&XmlNode> {
    node.children.iter().filter(|child| child.name != "#text").collect()
}

/// TeX's spelling of a character it would read as syntax.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\backslash "),
            '{' | '}' | '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '^' => out.push_str("\\hat{}"),
            '~' => out.push_str("\\sim "),
            '\u{2212}' => out.push('-'),
            '\u{00a0}' => out.push(' '),
            '\u{2061}' | '\u{2062}' | '\u{2063}' | '\u{2064}' => {}
            c => out.push(c),
        }
    }
    out
}

fn text(node: &XmlNode) -> String {
    super::xml::text(node).trim().to_owned()
}

fn group(node: Option<&XmlNode>) -> String {
    format!("{{{}}}", node.map(tex_of).unwrap_or_default())
}

fn row(nodes: &[&XmlNode]) -> String {
    nodes.iter().map(|node| tex_of(node)).collect::<Vec<_>>().join(" ")
}

fn tex_of(node: &XmlNode) -> String {
    if node.name == "#text" {
        return escape(node.text.trim());
    }
    let children = elements(node);
    match local(node) {
        "mi" => {
            let value = text(node);
            let normal = node.attr("mathvariant") == Some("normal");
            if value.chars().count() > 1 || normal {
                format!("\\mathrm{{{}}}", escape(&value))
            } else {
                escape(&value)
            }
        }
        "mn" => escape(&text(node)),
        "mo" => {
            let value = text(node);
            match value.as_str() {
                "∑" => "\\sum ".into(),
                "∏" => "\\prod ".into(),
                "∫" => "\\int ".into(),
                "→" => "\\to ".into(),
                "≤" => "\\le ".into(),
                "≥" => "\\ge ".into(),
                "≠" => "\\ne ".into(),
                "±" => "\\pm ".into(),
                "×" => "\\times ".into(),
                "÷" => "\\div ".into(),
                "⋅" | "·" => "\\cdot ".into(),
                "∞" => "\\infty ".into(),
                _ => escape(&value),
            }
        }
        "mtext" | "ms" => format!("\\text{{{}}}", escape(&text(node))),
        "mspace" => "\\ ".into(),
        "mfrac" => {
            let bevelled = node.attr("linethickness").is_some_and(|t| t.trim() == "0");
            if bevelled {
                format!("\\genfrac{{}}{{}}{{0pt}}{{}}{}{}", group(children.first().copied()), group(children.get(1).copied()))
            } else {
                format!("\\frac{}{}", group(children.first().copied()), group(children.get(1).copied()))
            }
        }
        "msqrt" => format!("\\sqrt{{{}}}", row(&children)),
        "mroot" => format!("\\sqrt[{}]{}", children.get(1).map(|n| tex_of(n)).unwrap_or_default(), group(children.first().copied())),
        "msub" => format!("{{{}}}_{}", children.first().map(|n| tex_of(n)).unwrap_or_default(), group(children.get(1).copied())),
        "msup" => format!("{{{}}}^{}", children.first().map(|n| tex_of(n)).unwrap_or_default(), group(children.get(1).copied())),
        "msubsup" => format!(
            "{{{}}}_{}^{}",
            children.first().map(|n| tex_of(n)).unwrap_or_default(),
            group(children.get(1).copied()),
            group(children.get(2).copied())
        ),
        "munder" => format!("\\underset{}{}", group(children.get(1).copied()), group(children.first().copied())),
        "mover" => {
            let accent = children.get(1).map(|n| text(n)).unwrap_or_default();
            let base = group(children.first().copied());
            match accent.as_str() {
                "^" | "ˆ" => format!("\\hat{base}"),
                "¯" | "‾" | "_" => format!("\\overline{base}"),
                "→" | "⃗" => format!("\\vec{base}"),
                "~" | "˜" => format!("\\tilde{base}"),
                "." | "˙" => format!("\\dot{base}"),
                _ => format!("\\overset{}{base}", group(children.get(1).copied())),
            }
        }
        "munderover" => format!(
            "{{{}}}_{}^{}",
            children.first().map(|n| tex_of(n)).unwrap_or_default(),
            group(children.get(1).copied()),
            group(children.get(2).copied())
        ),
        "mfenced" => {
            let open = node.attr("open").unwrap_or("(");
            let close = node.attr("close").unwrap_or(")");
            let separator = node.attr("separators").unwrap_or(",").trim().chars().next().map(String::from).unwrap_or_default();
            let inner: Vec<String> = children.iter().map(|n| tex_of(n)).collect();
            format!("\\left{} {} \\right{}", fence(open), inner.join(&separator), fence(close))
        }
        "menclose" => format!("\\boxed{{{}}}", row(&children)),
        "mtable" => {
            let rows: Vec<String> = children
                .iter()
                .filter(|row| matches!(local(row), "mtr" | "mlabeledtr"))
                .map(|row| elements(row).iter().map(|cell| row_of(cell)).collect::<Vec<_>>().join(" & "))
                .collect();
            format!("\\begin{{matrix}}{}\\end{{matrix}}", rows.join(" \\\\ "))
        }
        "mmultiscripts" => row(&children[..children.len().min(1)]),
        "mphantom" => format!("\\phantom{{{}}}", row(&children)),
        "semantics" => children.first().map(|n| tex_of(n)).unwrap_or_default(),
        "annotation" | "annotation-xml" | "mprescripts" | "none" => String::new(),
        _ => row(&children),
    }
}

fn row_of(node: &XmlNode) -> String {
    row(&elements(node))
}

fn fence(value: &str) -> &str {
    match value.trim() {
        "" => ".",
        "{" => "\\{",
        "}" => "\\}",
        "|" => "|",
        "‖" => "\\|",
        "⟨" | "〈" => "\\langle",
        "⟩" | "〉" => "\\rangle",
        other => other,
    }
}

/// The TeX for a `<math>` element: its LaTeX annotation when it carries one.
pub fn tex(math: &XmlNode) -> String {
    let annotation = super::xml::find(math, "math:annotation", None)
        .into_iter()
        .chain(super::xml::find(math, "annotation", None))
        .find(|node| node.attr("encoding").is_some_and(|e| e.to_ascii_lowercase().contains("tex")))
        .map(text);
    annotation.unwrap_or_else(|| row_of(math).split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    #[test]
    fn mathml_reads_as_tex() {
        let source = r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><mrow><mfrac><mi>a</mi><mn>2</mn></mfrac><mo>+</mo><msqrt><mi>x</mi></msqrt><mo>=</mo><msup><mi>e</mi><mi>y</mi></msup><mo>≤</mo><mi>sin</mi></mrow></math>"#;
        let node = crate::ui::right_panel::preview::xml::parse(source).unwrap();
        let math = node.children.first().unwrap();
        assert_eq!(super::tex(math), "\\frac{a}{2} + \\sqrt{x} = {e}^{y} \\le \\mathrm{sin}");
        let annotated = r#"<math xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mi>x</mi><annotation encoding="application/x-tex">x^2</annotation></semantics></math>"#;
        let node = crate::ui::right_panel::preview::xml::parse(annotated).unwrap();
        assert_eq!(super::tex(node.children.first().unwrap()), "x^2");
    }
}
