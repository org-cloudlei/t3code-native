//! Just enough KDL to find Niri's top-level nodes and their extents (`captureConfigKdl.ts`):
//! comments, raw and quoted strings, slashdash, and nesting. Anything else stays manual.

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub value: String,
    pub start: usize,
    pub end: usize,
    pub quoted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub header: Vec<Token>,
    pub children: Vec<Node>,
    pub start: usize,
    pub end: usize,
    /// The offset of the closing brace, for a node with children.
    pub close: Option<usize>,
}

fn invalid() -> String {
    "Couldn't read this Niri config. Use Advanced to configure it manually.".into()
}

/// The KDL whitespace the reader skips (BOM and Unicode spaces, not newlines).
fn blank(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\r' | '\u{feff}' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// JavaScript's `\s`.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

fn tokens(source: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut offset = 0;
    while offset < source.len() {
        let start = offset;
        let rest = &source[offset..];
        let Some(first) = rest.chars().next() else { break };
        if blank(first) {
            offset += first.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            offset = source[offset..].find('\n').map_or(source.len(), |n| offset + n);
            continue;
        }
        if rest.starts_with("/*") {
            offset += 2;
            let mut depth = 1;
            while depth > 0 && offset < source.len() {
                if source[offset..].starts_with("/*") {
                    depth += 1;
                    offset += 2;
                } else if source[offset..].starts_with("*/") {
                    depth -= 1;
                    offset += 2;
                } else {
                    offset += source[offset..].chars().next().map_or(1, char::len_utf8);
                }
            }
            if depth > 0 {
                return Err(invalid());
            }
            continue;
        }
        if let Some(after) = rest.strip_prefix('\\') {
            let spaces = after.len() - after.trim_start_matches(blank).len();
            if after[spaces..].starts_with('\n') {
                offset += 1 + spaces + 1;
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix('r') {
            let hashes = after.len() - after.trim_start_matches('#').len();
            if hashes <= 32 && after[hashes..].starts_with('"') {
                let open = 1 + hashes + 1;
                let terminator = format!("\"{}", "#".repeat(hashes));
                let body = offset + open;
                let Some(end) = source[body..].find(&terminator).map(|n| body + n) else {
                    return Err(invalid());
                };
                offset = end + terminator.len();
                tokens.push(Token {
                    value: source[body..end].to_owned(),
                    start,
                    end: offset,
                    quoted: true,
                });
                continue;
            }
        }
        if first == '"' {
            offset += 1;
            let bytes = source.as_bytes();
            while offset < source.len() && bytes[offset] != b'"' {
                if bytes[offset] == b'\\' {
                    offset += 1;
                }
                offset += 1;
            }
            if offset >= source.len() {
                return Err(invalid());
            }
            offset += 1;
            // KDL's unicode escapes differ from JSON; names needing those stay manual.
            let value: String = serde_json::from_str(&source[start..offset]).map_err(|_| invalid())?;
            tokens.push(Token {
                value,
                start,
                end: offset,
                quoted: true,
            });
            continue;
        }
        if rest.starts_with("/-") {
            offset += 2;
        } else if "{};\n=()".contains(first) {
            offset += 1;
        } else {
            while let Some(c) = source[offset..].chars().next() {
                if js_space(c) || "{};=\"()".contains(c) {
                    break;
                }
                if ["//", "/*", "/-"].iter().any(|p| source[offset..].starts_with(p)) {
                    break;
                }
                offset += c.len_utf8();
            }
        }
        if offset == start {
            return Err(invalid());
        }
        tokens.push(Token {
            value: source[start..offset].to_owned(),
            start,
            end: offset,
            quoted: false,
        });
    }
    Ok(tokens)
}

/// `readKdlNodes`.
pub fn read_nodes(source: &str) -> Result<Vec<Node>, String> {
    let tokens = tokens(source)?;
    let mut cursor = 0;
    fn is(token: Option<&Token>, value: &str) -> bool {
        token.is_some_and(|t| !t.quoted && t.value == value)
    }
    fn nodes(tokens: &[Token], cursor: &mut usize, nested: bool) -> Result<Vec<Node>, String> {
        let mut result = Vec::new();
        while *cursor < tokens.len() {
            if is(tokens.get(*cursor), "\n") || is(tokens.get(*cursor), ";") {
                *cursor += 1;
                continue;
            }
            if is(tokens.get(*cursor), "}") {
                if !nested {
                    return Err(invalid());
                }
                return Ok(result);
            }
            let disabled = is(tokens.get(*cursor), "/-");
            if disabled {
                *cursor += 1;
            }
            let Some(name) = tokens.get(*cursor).cloned() else {
                return Err(invalid());
            };
            *cursor += 1;
            if !name.quoted && ["{", "}", "=", ";", "\n", "("].contains(&name.value.as_str()) {
                return Err(invalid());
            }
            let mut node = Node {
                name: name.value.clone(),
                header: vec![name.clone()],
                children: Vec::new(),
                start: name.start,
                end: name.end,
                close: None,
            };
            while *cursor < tokens.len()
                && !is(tokens.get(*cursor), "\n")
                && !is(tokens.get(*cursor), ";")
                && !is(tokens.get(*cursor), "}")
            {
                let token = tokens[*cursor].clone();
                *cursor += 1;
                if is(Some(&token), "{") {
                    node.children = nodes(tokens, cursor, true)?;
                    let close = tokens.get(*cursor).cloned();
                    *cursor += 1;
                    let Some(close) = close.filter(|c| is(Some(c), "}")) else {
                        return Err(invalid());
                    };
                    node.close = Some(close.start);
                    node.end = close.end;
                    break;
                }
                node.end = token.end;
                node.header.push(token);
            }
            if !disabled {
                result.push(node);
            }
        }
        if nested {
            return Err(invalid());
        }
        Ok(result)
    }
    nodes(&tokens, &mut cursor, false)
}
