//! What a markdown link points at, as `ChatMarkdown`'s `a` renderer decides it: an assistant
//! citation (`shared/assistantCitations.ts`), a thread (`shared/threadLinks.ts`), a file
//! (`parseMarkdownFileLink` and `inlineCodeFilePathCandidate` in `shared/markdownLinks.ts`), or a
//! web page.

use serde_json::Value;

/// A file a link names, with the position after it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FileTarget {
    /// The path as written, decoded and without its position.
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl FileTarget {
    /// `fileLinkLabel` without the parent suffix: the file's name and its line.
    pub fn label(&self) -> String {
        let trimmed = self.path.trim_end_matches(['/', '\\']);
        let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
        let name = if name.is_empty() { &self.path } else { name };
        match (self.line, self.column) {
            (Some(line), Some(column)) => format!("{name}:{line}:{column}"),
            (Some(line), None) => format!("{name}:{line}"),
            _ => name.to_owned(),
        }
    }

    /// `path:line:column`, as the server's editor launcher reads it.
    pub fn with_position(&self) -> String {
        match (self.line, self.column) {
            (Some(line), Some(column)) => format!("{}:{line}:{column}", self.path),
            (Some(line), None) => format!("{}:{line}", self.path),
            _ => self.path.clone(),
        }
    }
}

const EXTENSIONLESS: &[&str] = &[
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Dockerfile",
    "Containerfile",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Brewfile",
    "Caddyfile",
    "Vagrantfile",
    "Jenkinsfile",
    "Podfile",
    "Fastfile",
    "BUILD",
    "WORKSPACE",
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "CHANGELOG",
    "README",
    "CODEOWNERS",
];

const POSIX_ROOTS: &[&str] = &[
    "/Users/",
    "/home/",
    "/tmp/",
    "/var/",
    "/etc/",
    "/opt/",
    "/mnt/",
    "/Volumes/",
    "/private/",
    "/root/",
    "/usr/",
    "/bin/",
    "/sbin/",
    "/lib/",
    "/lib64/",
    "/srv/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/run/",
    "/boot/",
    "/media/",
    "/workspace/",
    "/workspaces/",
];

const HOST_TLDS: &[&str] = &[
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz",
    "xyz", "me", "tv", "gg", "chat", "cloud", "site", "online", "tech", "store", "link",
];

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

fn windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

/// `^[a-z][a-z\d+.-]*:` that is not a drive or a `:line` position.
fn external_scheme(path: &str) -> bool {
    if windows_absolute(path) {
        return false;
    }
    let Some((scheme, rest)) = path.split_once(':') else {
        return false;
    };
    let scheme_ok = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
    if !scheme_ok {
        return false;
    }
    if rest.starts_with("//") {
        return true;
    }
    !position_only(rest)
}

fn position_only(text: &str) -> bool {
    let mut parts = text.splitn(2, [':', '-']);
    let first = parts.next().unwrap_or("");
    !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_digit())
        && parts
            .next()
            .is_none_or(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// `:12`, `:12:3` or `:12-20` at the end of a path.
fn split_position(path: &str) -> (&str, Option<u32>, Option<u32>) {
    let mut end = path.len();
    let mut numbers: Vec<u32> = Vec::new();
    for _ in 0..2 {
        let head = &path[..end];
        let Some(at) = head.rfind([':', '-']) else {
            break;
        };
        let digits = &head[at + 1..];
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            break;
        }
        // A range's end (`-20`) only follows a line.
        if head.as_bytes()[at] == b'-' && numbers.is_empty() {
            let before = &head[..at];
            if !before
                .rfind(':')
                .is_some_and(|colon| before[colon + 1..].bytes().all(|b| b.is_ascii_digit()))
            {
                break;
            }
            end = at;
            continue;
        }
        if head.as_bytes()[at] != b':' {
            break;
        }
        numbers.insert(0, digits.parse().unwrap_or(0));
        end = at;
    }
    if end == 0 || numbers.is_empty() {
        return (path, None, None);
    }
    (&path[..end], numbers.first().copied(), numbers.get(1).copied())
}

/// `#L12`, `#L12C3` or `#L12-L20` after a path.
fn hash_position(hash: &str) -> (Option<u32>, Option<u32>) {
    let Some(rest) = hash.strip_prefix('L') else {
        return (None, None);
    };
    let line: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = &rest[line.len()..];
    let column: String = after
        .strip_prefix('C')
        .map(|c| c.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    (line.parse().ok(), column.parse().ok())
}

fn elided(path: &str) -> bool {
    path.split(['/', '\\']).any(|segment| {
        segment == "…" || (segment.len() >= 3 && segment.bytes().all(|b| b == b'.'))
    })
}

fn has_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty()
            && !ext.is_empty()
            && ext
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || "._$+@()[]-".contains(c)
}

/// `looksLikeFilePath`: a rooted or `./` path, a known file, a relative path with a folder, or a
/// name with an extension.
fn looks_like_file(path: &str) -> bool {
    if windows_absolute(path) || path.starts_with("./") || path.starts_with("../") || path.starts_with("~/") {
        return true;
    }
    if path.starts_with('/') {
        let name = path.rsplit('/').next().unwrap_or("");
        return POSIX_ROOTS.iter().any(|root| path.starts_with(root))
            && (has_extension(name) || EXTENSIONLESS.contains(&name) || name.is_empty());
    }
    if EXTENSIONLESS.contains(&path) {
        return true;
    }
    let segments: Vec<&str> = path.split('/').collect();
    let words_ok = |segment: &str| {
        !segment.is_empty()
            && segment
                .split(' ')
                .all(|word| !word.is_empty() && word.chars().all(name_char))
    };
    if segments.len() > 1 {
        let (last, folders) = segments.split_last().unwrap_or((&"", &[]));
        return folders.iter().all(|s| words_ok(s)) && (last.is_empty() || words_ok(last));
    }
    words_ok(path) && !path.contains('@') && has_extension(path)
}

/// `parseMarkdownFileLink`: the file a link's destination names.
pub fn file_link(href: &str) -> Option<FileTarget> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.starts_with("//") {
        return None;
    }
    let (path, hash) = if let Some(rest) = href
        .strip_prefix("file://")
        .or_else(|| href.strip_prefix("FILE://"))
    {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        match rest.split_once('#') {
            Some((path, hash)) => (path.to_owned(), hash.to_owned()),
            None => (rest.to_owned(), String::new()),
        }
    } else if let Some(rest) = href.strip_prefix("sandbox:") {
        (rest.to_owned(), String::new())
    } else {
        let without_query = href.split('?').next().unwrap_or(href);
        match without_query.split_once('#') {
            Some((path, hash)) => (path.to_owned(), hash.to_owned()),
            None => (without_query.to_owned(), String::new()),
        }
    };
    let mut path = percent_decode(path.trim());
    // `/C:/x` from a file URL.
    if path.len() > 3 && path.starts_with('/') && windows_absolute(&path[1..]) {
        path.remove(0);
    }
    if path.is_empty() || external_scheme(&path) {
        return None;
    }
    let hash = percent_decode(&hash);
    let (bare, line, column) = split_position(&path);
    let (line, column) = match hash_position(&hash) {
        (Some(line), column) => (Some(line), column),
        _ => (line, column),
    };
    let bare = bare.to_owned();
    if elided(&bare) {
        return None;
    }
    let candidate = if bare.contains('\\') && !windows_absolute(&bare) && !bare.starts_with('\\') {
        bare.replace('\\', "/")
    } else {
        bare
    };
    looks_like_file(&candidate).then_some(FileTarget {
        path: candidate,
        line,
        column,
    })
}

/// `inlineCodeFilePathCandidate`: inline code that names a file.
pub fn inline_code_file(code: &str) -> Option<FileTarget> {
    let trimmed = code.trim();
    if trimmed.is_empty() || trimmed.contains('`') || trimmed.contains(['<', '>']) {
        return None;
    }
    if trimmed.contains(char::is_whitespace) {
        return None;
    }
    let candidate = if windows_absolute(trimmed) {
        trimmed.to_owned()
    } else {
        trimmed.replace('\\', "/")
    };
    let (bare, line, _) = split_position(&candidate);
    let has_position = line.is_some();
    if !has_position && !candidate.contains(['/', '\\']) {
        return None;
    }
    if elided(bare) {
        return None;
    }
    let explicit = candidate.starts_with("./")
        || candidate.starts_with("../")
        || candidate.starts_with("~/")
        || candidate.starts_with('/')
        || windows_absolute(&candidate);
    if !explicit {
        if bare.ends_with('/') {
            return None;
        }
        let first = bare.split('/').next().unwrap_or(bare);
        if first == "localhost"
            || first.rsplit_once('.').is_some_and(|(_, tld)| HOST_TLDS.contains(&tld.to_ascii_lowercase().as_str()))
        {
            return None;
        }
        let name = bare.rsplit('/').next().unwrap_or(bare);
        // `v1.2.3`, `node@20.1`.
        let version = name
            .char_indices()
            .any(|(i, c)| c == '.' && i > 0 && name.as_bytes()[i - 1].is_ascii_digit() && name[i + 1..].starts_with(|c: char| c.is_ascii_digit()));
        if version || (!has_extension(name) && !EXTENSIONLESS.contains(&name)) {
            return None;
        }
    }
    file_link(&candidate)
}

/// A thread a `t3-thread://` link names (`parseThreadLinkHref`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThreadTarget {
    pub environment_id: Option<String>,
    pub thread_id: String,
}

const HOSTED_THREADS: &str = "https://app.t3.codes/threads/";

pub fn thread_link(href: &str) -> Option<ThreadTarget> {
    let id_ok = |id: &str| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-.%".contains(c))
    };
    if let Some(id) = href.strip_prefix("t3-thread://v1/") {
        return id_ok(id).then(|| ThreadTarget {
            environment_id: None,
            thread_id: id.to_owned(),
        });
    }
    let path = href
        .strip_prefix("t3-thread://v2/")
        .or_else(|| href.strip_prefix(HOSTED_THREADS))?;
    let (environment, thread) = path.split_once('/')?;
    (id_ok(environment) && id_ok(thread)).then(|| ThreadTarget {
        environment_id: Some(percent_decode(environment)),
        thread_id: percent_decode(thread),
    })
}

/// A passage quoted from a response (`AssistantCitation`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Citation {
    pub environment_id: String,
    pub thread_id: String,
    pub message_id: String,
    pub text: String,
    pub start: u64,
    pub end: u64,
    pub prefix: String,
    pub suffix: String,
    pub comment: Option<String>,
}

const CITATION_PREFIX: &str = "t3-citation://v1/";

impl Citation {
    pub fn from_value(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            environment_id: text("environmentId")?,
            thread_id: text("threadId")?,
            message_id: text("messageId")?,
            text: text("text")?,
            start: value.get("start").and_then(Value::as_u64)?,
            end: value.get("end").and_then(Value::as_u64)?,
            prefix: text("prefix").unwrap_or_default(),
            suffix: text("suffix").unwrap_or_default(),
            comment: text("comment"),
        })
    }

    /// `formatAssistantCitationHref`.
    pub fn href(&self) -> String {
        let part = |value: &str| {
            let mut out = String::new();
            for byte in value.bytes() {
                match byte {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        out.push(byte as char)
                    }
                    _ => out.push_str(&format!("%{byte:02X}")),
                }
            }
            out
        };
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("text", &self.text)
            .append_pair("start", &self.start.to_string())
            .append_pair("end", &self.end.to_string())
            .append_pair("prefix", &self.prefix)
            .append_pair("suffix", &self.suffix);
        if let Some(comment) = &self.comment {
            query.append_pair("comment", comment);
        }
        format!(
            "{CITATION_PREFIX}{}/{}/{}?{}",
            part(&self.environment_id),
            part(&self.thread_id),
            part(&self.message_id),
            query.finish()
        )
    }

    /// `serializeAssistantCitation`.
    pub fn markdown(&self) -> String {
        format!("[Assistant quote]({})", self.href())
    }

    /// `assistantCitationLabel`: the comment or the quote, whitespace collapsed, cut at 64 units.
    pub fn label(&self) -> String {
        let preview = self
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or(&self.text);
        crate::model::prompt::citation_label(preview)
    }

    /// The whole response, rather than a passage of it.
    pub fn whole(&self) -> bool {
        self.prefix.is_empty() && self.suffix.is_empty()
    }
}

/// `parseAssistantCitationHref`.
pub fn citation(href: &str) -> Option<Citation> {
    let rest = href.strip_prefix(CITATION_PREFIX)?;
    if href.len() > 400_000 {
        return None;
    }
    let (path, query) = rest.split_once('?')?;
    if query.contains('#') {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    let [environment, thread, message] = parts.as_slice() else {
        return None;
    };
    let mut fields: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        fields.entry(key.into_owned()).or_default().push(value.into_owned());
    }
    let one = |key: &str| match fields.get(key).map(Vec::as_slice) {
        Some([value]) => Some(value.clone()),
        _ => None,
    };
    let required = ["text", "start", "end", "prefix", "suffix"];
    let expected = required.len() + usize::from(fields.contains_key("comment"));
    if fields.len() != expected || required.iter().any(|key| one(key).is_none()) {
        return None;
    }
    let number = |key: &str| {
        one(key)
            .filter(|v| !v.is_empty() && v.len() <= 16 && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse().ok())
    };
    let citation = Citation {
        environment_id: percent_decode(environment),
        thread_id: percent_decode(thread),
        message_id: percent_decode(message),
        text: one("text")?,
        start: number("start")?,
        end: number("end")?,
        prefix: one("prefix")?,
        suffix: one("suffix")?,
        comment: if fields.contains_key("comment") {
            Some(one("comment")?)
        } else {
            None
        },
    };
    (!citation.text.is_empty()
        && citation.text.encode_utf16().count() <= 8_000
        && citation.prefix.encode_utf16().count() <= 32
        && citation.suffix.encode_utf16().count() <= 32)
        .then_some(citation)
}

/// Whether a click on this link leaves the app for the system browser or mail client.
pub fn web(href: &str) -> bool {
    let lower = href.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

/// `resolveExternalWebLinkHost`: the host an `http(s)` link's favicon is for.
pub fn web_host(href: &str) -> Option<String> {
    let parsed = url::Url::parse(href).ok()?;
    matches!(parsed.scheme(), "http" | "https")
        .then(|| parsed.host_str().map(str::to_owned))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::{Citation, citation, file_link, inline_code_file, thread_link};

    #[test]
    fn file_links_take_their_position() {
        let target = file_link("src/math.ts:12:3").unwrap();
        assert_eq!((target.path.as_str(), target.line, target.column), ("src/math.ts", Some(12), Some(3)));
        assert_eq!(target.label(), "math.ts:12:3");
        let hashed = file_link("./src/a%20b.ts#L4").unwrap();
        assert_eq!((hashed.path.as_str(), hashed.line), ("./src/a b.ts", Some(4)));
        assert_eq!(file_link("file:///home/me/x.rs").unwrap().path, "/home/me/x.rs");
        assert_eq!(file_link("README.md").unwrap().path, "README.md");
        assert!(file_link("https://x.dev/a.ts").is_none());
        assert!(file_link("mailto:me@x.dev").is_none());
        assert!(file_link("#top").is_none());
        assert!(file_link("me@example.com").is_none());
        assert!(file_link("src/.../a.ts").is_none());
        assert!(file_link("/api/users").is_none());
    }

    #[test]
    fn inline_code_names_files_only_when_shaped_like_one() {
        assert_eq!(inline_code_file("src/ui/chat.rs").unwrap().path, "src/ui/chat.rs");
        assert_eq!(inline_code_file("main.rs:40").unwrap().line, Some(40));
        assert!(inline_code_file("clamp").is_none());
        assert!(inline_code_file("npm test").is_none());
        assert!(inline_code_file("example.com/a.html").is_none());
        assert!(inline_code_file("v1.2/x").is_none());
        assert!(inline_code_file("foo/bar").is_none());
    }

    #[test]
    fn thread_links_name_their_thread() {
        assert_eq!(thread_link("t3-thread://v1/thread_a").unwrap().thread_id, "thread_a");
        let v2 = thread_link("t3-thread://v2/env-1/thread_b").unwrap();
        assert_eq!(v2.environment_id.as_deref(), Some("env-1"));
        assert!(thread_link("https://x.dev").is_none());
    }

    #[test]
    fn citations_round_trip_their_href() {
        let quoted = Citation {
            environment_id: "env-1".into(),
            thread_id: "t1".into(),
            message_id: "m 1".into(),
            text: "I added `clamp` & tests".into(),
            start: 5,
            end: 28,
            prefix: "Done ".into(),
            suffix: " pass.".into(),
            comment: Some("why?".into()),
        };
        let href = quoted.href();
        assert!(href.starts_with("t3-citation://v1/env-1/t1/m%201?text=I+added+"));
        assert_eq!(citation(&href), Some(quoted.clone()));
        let markdown = quoted.markdown();
        assert!(markdown.starts_with("[Assistant quote](t3-citation://"));
        assert!(citation("t3-citation://v1/a/b/c?text=x").is_none());
    }
}
