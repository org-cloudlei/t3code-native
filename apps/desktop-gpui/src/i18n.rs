//! UI copy in the user's language, from the web app's gt catalogs (`apps/web/src/i18n`). Call
//! sites pass the English source exactly as the web writes it (`t("Settle thread")`), with the
//! web's `$context` through [`t_ctx`]. gt keys every message by a hash of its source and context
//! (`hashSource`), so a lookup finds the very entry the web shows, not just one with the same
//! words. Only the active locale's catalog is parsed, when it is picked.

// TEMPORARY until the translation round adopts every helper; removed when it merges.
#![allow(dead_code)]

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

include!(concat!(env!("OUT_DIR"), "/i18n.rs"));

pub const SUPPORTED: [&str; 11] = ["en", "de", "es", "fr", "ja", "ko", "pl", "pt-BR", "ru", "sv", "zh"];

struct Active {
    locale: &'static str,
    /// gt hash → translated message; empty for English.
    messages: HashMap<String, Value>,
    /// [`rich_key`] of an English JSX message → its parts in the active locale.
    rich: Option<HashMap<String, Vec<Rich>>>,
}

#[cfg(not(test))]
static ACTIVE: RwLock<Option<Active>> = RwLock::new(None);

// Tests run on parallel threads; each keeps its own locale so one switching it never changes
// what another asserts.
#[cfg(test)]
thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Active>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn read<R>(f: impl FnOnce(Option<&Active>) -> R) -> R {
    f(ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref())
}

#[cfg(not(test))]
fn write<R>(f: impl FnOnce(&mut Option<Active>) -> R) -> R {
    f(&mut ACTIVE.write().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
fn read<R>(f: impl FnOnce(Option<&Active>) -> R) -> R {
    ACTIVE.with(|active| f(active.borrow().as_ref()))
}

#[cfg(test)]
fn write<R>(f: impl FnOnce(&mut Option<Active>) -> R) -> R {
    ACTIVE.with(|active| f(&mut active.borrow_mut()))
}

fn catalog(locale: &str) -> serde_json::Map<String, Value> {
    CATALOGS
        .iter()
        .find(|(name, _)| *name == locale)
        .and_then(|(_, packed)| {
            let mut json = Vec::with_capacity(packed.len() * 4);
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(*packed), &mut json).ok()?;
            serde_json::from_slice(&json).ok()
        })
        .unwrap_or_default()
}

/// `matchSupportedLocale` (`packages/client-runtime/src/locales.ts`): Simplified `zh` never
/// stands in for a Traditional tag.
fn match_supported(tag: &str) -> Option<&'static str> {
    let normalized = tag.trim().to_lowercase().replace('_', "-");
    let language = normalized.split('-').next().unwrap_or("");
    let exact = SUPPORTED.iter().find(|l| l.to_lowercase() == normalized).copied();
    let traditional = ["zh-hant", "zh-tw", "zh-hk", "zh-mo"]
        .iter()
        .any(|prefix| normalized.starts_with(prefix));
    if exact.is_some() || traditional {
        return exact;
    }
    SUPPORTED.iter().find(|l| l.to_lowercase() == language).copied()
}

/// `resolveLocale`: the saved language when supported, else the first supported system tag.
pub fn resolve(language: &str, system: &[String]) -> &'static str {
    if let Some(exact) = SUPPORTED.iter().find(|l| **l == language) {
        return exact;
    }
    system
        .iter()
        .find_map(|tag| match_supported(tag))
        .unwrap_or("en")
}

/// The host's preferred languages, most preferred first (`LANGUAGE`, then the POSIX locale).
pub fn system_locales() -> Vec<String> {
    let mut tags = Vec::new();
    if let Ok(list) = std::env::var("LANGUAGE") {
        tags.extend(list.split(':').filter(|t| !t.is_empty()).map(str::to_owned));
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let tag = value.split(['.', '@']).next().unwrap_or("").to_owned();
            if !tag.is_empty() && tag != "C" && tag != "POSIX" {
                tags.push(tag);
            }
        }
    }
    tags
}

/// Applies the saved `language` client setting ("system" follows the host).
pub fn apply(prefs: &crate::prefs::Prefs) -> bool {
    let language = crate::ui::settings::client_value(prefs, "language");
    set_locale(resolve(language.as_str().unwrap_or("en"), &system_locales()))
}

/// Activates a locale. Returns whether it changed.
pub fn set_locale(locale: &str) -> bool {
    let locale = SUPPORTED.iter().copied().find(|l| *l == locale).unwrap_or("en");
    if read(|active| active.is_some_and(|a| a.locale == locale)) {
        return false;
    }
    let messages = if locale == "en" {
        HashMap::new()
    } else {
        catalog(locale).into_iter().collect()
    };
    write(|active| {
        *active = Some(Active {
            locale,
            messages,
            rich: None,
        })
    });
    true
}

/// The active locale (`en` until one is applied).
pub fn locale() -> &'static str {
    read(|active| active.map_or("en", |a| a.locale))
}

/// gt's `hashSource` for an ICU message: the first 16 hex digits of the SHA-256 of
/// `stableStringify({ context?, dataFormat: "ICU", source })`.
fn gt_hash(source: &str, context: Option<&str>, data_format: &str) -> String {
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let context = context.map(|c| format!("\"context\":{},", quote(c))).unwrap_or_default();
    let json = format!("{{{context}\"dataFormat\":{},\"source\":{}}}", quote(data_format), quote(source));
    let digest = Sha256::digest(json.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn lookup(source: &str, context: Option<&str>) -> String {
    lookup_as(source, context, "ICU")
}

/// `data_format`: `ICU` for `msg`/`gt` strings, `JSX` for a plain-text `<T>` message.
fn lookup_as(source: &str, context: Option<&str>, data_format: &str) -> String {
    debug_missing(source, context, data_format);
    read(|active| match active {
        Some(active) if active.locale != "en" => active
            .messages
            .get(&gt_hash(source, context, data_format))
            .and_then(plain_text)
            .unwrap_or_else(|| source.to_owned()),
        _ => source.to_owned(),
    })
}

/// A message's text: a string, or a `<T>` message's strings when it holds nothing else.
fn plain_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => items.iter().map(plain_text).collect(),
        _ => None,
    }
}

/// The active locale's text for an English source message, or the source itself.
pub fn t(source: &str) -> String {
    unescape(&lookup(source, None))
}

/// A plain-text `<T>` message (`<T>No projects yet</T>`), which gt keys as JSX.
pub fn t_jsx(source: &str) -> String {
    lookup_as(source, None, "JSX")
}

/// [`t_jsx`] for `<T context="…">`.
pub fn t_jsx_ctx(source: &str, context: &str) -> String {
    lookup_as(source, Some(context), "JSX")
}

/// [`t`] for a message the web gives a `$context`, which tells same-worded messages apart.
pub fn t_ctx(source: &str, context: &str) -> String {
    unescape(&lookup(source, Some(context)))
}

/// [`t`] with ICU arguments: `{name}`, `plural` (with `#`), `select` and `selectordinal`.
pub fn t_with(source: &str, args: &[(&str, &str)]) -> String {
    format_icu(&lookup(source, None), args, locale())
}

/// [`t_with`] for a message with a `$context`.
pub fn t_ctx_with(source: &str, context: &str, args: &[(&str, &str)]) -> String {
    format_icu(&lookup(source, Some(context)), args, locale())
}

/// `T3_DEBUG_I18N=1` lists every source that is not in the English catalog, once each, so a
/// typo'd call site shows instead of silently staying English.
fn debug_missing(source: &str, context: Option<&str>, data_format: &str) {
    static KNOWN: OnceLock<Option<std::collections::HashSet<String>>> = OnceLock::new();
    static SEEN: RwLock<Option<std::collections::HashSet<String>>> = RwLock::new(None);
    let Some(known) = KNOWN.get_or_init(|| {
        std::env::var_os("T3_DEBUG_I18N").map(|_| catalog("en").into_iter().map(|(hash, _)| hash).collect())
    }) else {
        return;
    };
    if known.contains(&gt_hash(source, context, data_format)) {
        return;
    }
    let mut seen = SEEN.write().unwrap_or_else(|e| e.into_inner());
    if seen.get_or_insert_with(Default::default).insert(format!("{data_format}{context:?}{source}")) {
        let context = context.map(|c| format!(" ({c})")).unwrap_or_default();
        eprintln!("i18n missing ({data_format}): {source:?}{context}");
    }
}

/// ICU's quoting with no arguments: `''` is an apostrophe and `'{…}'` is literal.
fn unescape(message: &str) -> String {
    if !message.contains('\'') {
        return message.to_owned();
    }
    format_icu(message, &[], locale())
}

fn format_icu(message: &str, args: &[(&str, &str)], locale: &str) -> String {
    // An argument a plural or ordinal selects on is a JS number in the web, which
    // intl-messageformat writes with the locale's grouping wherever it appears.
    let numeric: Vec<&str> = args
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| {
            let compact: String = message.chars().filter(|c| !c.is_whitespace()).collect();
            compact.contains(&format!("{{{name},plural,")) || compact.contains(&format!("{{{name},selectordinal,"))
        })
        .collect();
    let icu = Icu { args, locale, numeric };
    icu.format(message, None)
}

struct Icu<'a> {
    args: &'a [(&'a str, &'a str)],
    locale: &'a str,
    numeric: Vec<&'a str>,
}

impl Icu<'_> {
    /// `hash`: the number a `#` inside a plural branch stands for.
    fn format(&self, message: &str, hash: Option<&str>) -> String {
        let chars: Vec<char> = message.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '\'' if chars.get(i + 1) == Some(&'\'') => {
                    out.push('\'');
                    i += 2;
                }
                '\'' if matches!(chars.get(i + 1), Some('{' | '}' | '#')) => {
                    let end = chars[i + 1..].iter().position(|c| *c == '\'').map_or(chars.len(), |p| i + 1 + p);
                    out.extend(&chars[i + 1..end]);
                    i = end + 1;
                }
                '#' if hash.is_some() => {
                    out.push_str(&number_text(hash.unwrap_or_default(), self.locale));
                    i += 1;
                }
                '{' => {
                    let Some(end) = matching_brace(&chars, i) else {
                        out.extend(&chars[i..]);
                        break;
                    };
                    let inner: String = chars[i + 1..end].iter().collect();
                    out.push_str(&self.argument(&inner, hash));
                    i = end + 1;
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        out
    }

    fn argument(&self, inner: &str, hash: Option<&str>) -> String {
        let mut parts = inner.splitn(3, ',').map(str::trim);
        let name = parts.next().unwrap_or("");
        let value = self.args.iter().find(|(key, _)| *key == name).map(|(_, v)| *v);
        let kind = parts.next();
        let Some(cases) = parts.next() else {
            return match (kind, value) {
                (Some("number"), Some(value)) => number_text(&canonical(value, self.locale), self.locale),
                (_, Some(value)) if self.numeric.contains(&name) => {
                    number_text(&canonical(value, self.locale), self.locale)
                }
                (_, Some(value)) => value.to_owned(),
                _ => format!("{{{inner}}}"),
            };
        };
        let value = value.unwrap_or("");
        let pick = |key: &str| case(cases, key);
        let chosen = match kind {
            Some("plural" | "selectordinal") => {
                let number = canonical(value, self.locale);
                let category = if kind == Some("plural") {
                    plural(self.locale, &number)
                } else {
                    ordinal(self.locale, &number)
                };
                let chosen = pick(&format!("={number}")).or_else(|| pick(category)).or_else(|| pick("other"));
                return chosen.map_or_else(String::new, |c| self.format(&c, Some(&number)));
            }
            Some("select") => pick(value).or_else(|| pick("other")),
            _ => None,
        };
        chosen.map_or_else(String::new, |c| self.format(&c, hash))
    }
}

/// A number as a call site passed it, raw (`1234`) or already in the locale's format (`1.234` in
/// German, from [`number`]), as a plain decimal.
fn canonical(value: &str, locale: &str) -> String {
    let value = value.trim();
    let (group, decimal) = separators(locale);
    let grouped = value.contains(group) || (group == "\u{202f}" && value.contains('\u{a0}'));
    if !grouped && value.parse::<f64>().is_ok() {
        return value.to_owned();
    }
    let plain: String = value
        .replace(group, "")
        .replace('\u{a0}', "")
        .replace('\u{2212}', "-")
        .replace(decimal, ".");
    if plain.parse::<f64>().is_ok() { plain } else { value.to_owned() }
}

fn separators(locale: &str) -> (&'static str, &'static str) {
    match locale {
        "de" | "pt-BR" | "es" => (".", ","),
        "fr" => ("\u{202f}", ","),
        "pl" | "ru" | "sv" => ("\u{a0}", ","),
        _ => (",", "."),
    }
}

fn matching_brace(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (offset, c) in chars[open..].iter().enumerate() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn case(cases: &str, key: &str) -> Option<String> {
    let chars: Vec<char> = cases.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let start = i;
        while i < chars.len() && chars[i] != '{' && !chars[i].is_whitespace() {
            i += 1;
        }
        let label: String = chars[start..i].iter().collect();
        while i < chars.len() && chars[i] != '{' {
            i += 1;
        }
        let end = matching_brace(&chars, i)?;
        if label == key {
            return Some(chars[i + 1..end].iter().collect());
        }
        i = end + 1;
    }
    None
}

/// The operands CLDR plural rules read: the integer part and the visible fraction digits.
fn operands(value: &str) -> (u64, usize) {
    // A message's numbers are JS numbers, so `2.0` is 2.
    let value = value.trim().parse::<f64>().map_or_else(|_| value.trim().to_owned(), |n| n.abs().to_string());
    let (int, fraction) = value.split_once('.').unwrap_or((&value, ""));
    (int.parse().unwrap_or(0), fraction.len())
}

/// `Intl.PluralRules(locale).select`: the CLDR cardinal category of `value`.
fn plural(locale: &str, value: &str) -> &'static str {
    let (i, v) = operands(value);
    let million = i != 0 && i % 1_000_000 == 0 && v == 0;
    let (i10, i100) = (i % 10, i % 100);
    match locale {
        "ja" | "ko" | "zh" => "other",
        "fr" | "pt-BR" if i <= 1 => "one",
        "fr" | "pt-BR" | "es" if million => "many",
        "es" if i == 1 && v == 0 => "one",
        "pl" if v == 0 && i == 1 => "one",
        "pl" if v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100) => "few",
        "pl" if v == 0 => "many",
        "ru" if v == 0 && i10 == 1 && i100 != 11 => "one",
        "ru" if v == 0 && (2..=4).contains(&i10) && !(12..=14).contains(&i100) => "few",
        "ru" if v == 0 => "many",
        "en" | "de" | "sv" if i == 1 && v == 0 => "one",
        _ => "other",
    }
}

/// `Intl.PluralRules(locale, { type: "ordinal" }).select`.
fn ordinal(locale: &str, value: &str) -> &'static str {
    let (n, _) = operands(value);
    let (n10, n100) = (n % 10, n % 100);
    match locale {
        "en" if n10 == 1 && n100 != 11 => "one",
        "en" if n10 == 2 && n100 != 12 => "two",
        "en" if n10 == 3 && n100 != 13 => "few",
        "sv" if (n10 == 1 || n10 == 2) && n100 != 11 && n100 != 12 => "one",
        "fr" if n == 1 => "one",
        _ => "other",
    }
}

/// `Intl.NumberFormat(locale).format` for a plain decimal number written as text.
fn number_text(value: &str, locale: &str) -> String {
    let value = value.trim();
    let (negative, digits) = value.strip_prefix('-').map_or((false, value), |rest| (true, rest));
    let (int, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return value.to_owned();
    }
    let (group, decimal) = separators(locale);
    let min_grouping = if matches!(locale, "es" | "pl") { 2 } else { 1 };
    let grouped = if int.len() > 3 && int.len() >= 3 + min_grouping {
        let mut out = String::new();
        for (index, c) in int.chars().enumerate() {
            if index > 0 && (int.len() - index) % 3 == 0 {
                out.push_str(group);
            }
            out.push(c);
        }
        out
    } else {
        int.to_owned()
    };
    let sign = match (negative, locale) {
        (false, _) => "",
        (true, "sv") => "\u{2212}",
        (true, _) => "-",
    };
    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}{decimal}{fraction}")
    }
}

/// `Intl.NumberFormat(locale).format(n)` in the active locale.
pub fn number(n: impl std::fmt::Display) -> String {
    number_text(&n.to_string(), locale())
}

/// `Intl.DateTimeFormat(locale, { dateStyle: "long" })` for a calendar date, in the active locale.
pub fn long_date(year: i32, month: u32, day: u32) -> String {
    let index = month.clamp(1, 12) as usize - 1;
    let name = |names: [&'static str; 12]| names[index];
    match locale() {
        "de" => format!(
            "{day}. {} {year}",
            name(["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"])
        ),
        "es" => format!(
            "{day} de {} de {year}",
            name(["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"])
        ),
        "fr" => format!(
            "{day} {} {year}",
            name(["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"])
        ),
        "pt-BR" => format!(
            "{day} de {} de {year}",
            name(["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"])
        ),
        "pl" => format!(
            "{day} {} {year}",
            name(["stycznia", "lutego", "marca", "kwietnia", "maja", "czerwca", "lipca", "sierpnia", "września", "października", "listopada", "grudnia"])
        ),
        "ru" => format!(
            "{day} {} {year} г.",
            name(["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"])
        ),
        "sv" => format!(
            "{day} {} {year}",
            name(["januari", "februari", "mars", "april", "maj", "juni", "juli", "augusti", "september", "oktober", "november", "december"])
        ),
        "ja" | "zh" => format!("{year}年{month}月{day}日"),
        "ko" => format!("{year}년 {month}월 {day}일"),
        _ => format!(
            "{} {day}, {year}",
            name(["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"])
        ),
    }
}

/// A part of a rich (`<T>`) message: text, an interpolated value (`{1}` in its key), or an
/// element (`<code>…</code>`); a `Branch` element carries its alternatives.
#[derive(Clone, Debug, PartialEq)]
pub enum Rich {
    Text(String),
    Value(u64),
    Element {
        tag: String,
        index: u64,
        children: Vec<Rich>,
        branches: Vec<(String, Vec<Rich>)>,
    },
}

/// The key a call site names a rich message by: its English text, values as `{index}`, elements
/// as `<tag>…</tag>` (`<tag/>` when empty), a `Branch` by its default content.
fn rich_key(parts: &[Rich]) -> String {
    let mut key = String::new();
    for part in parts {
        match part {
            Rich::Text(text) => key.push_str(text),
            Rich::Value(index) => key.push_str(&format!("{{{index}}}")),
            Rich::Element { tag, children, .. } if children.is_empty() => key.push_str(&format!("<{tag}/>")),
            Rich::Element { tag, children, .. } => {
                key.push_str(&format!("<{tag}>{}</{tag}>", rich_key(children)));
            }
        }
    }
    key
}

fn rich_parts(value: &Value) -> Vec<Rich> {
    match value {
        Value::String(text) => vec![Rich::Text(text.clone())],
        Value::Array(items) => items.iter().flat_map(rich_parts).collect(),
        Value::Object(object) if object.get("k").is_some_and(Value::is_string) => {
            vec![Rich::Value(object.get("i").and_then(Value::as_u64).unwrap_or(0))]
        }
        Value::Object(object) => {
            let branches = object
                .get("d")
                .and_then(|d| d.get("b"))
                .and_then(Value::as_object)
                .map(|b| b.iter().map(|(name, content)| (name.clone(), rich_parts(content))).collect())
                .unwrap_or_default();
            vec![Rich::Element {
                tag: object.get("t").and_then(Value::as_str).unwrap_or("span").to_owned(),
                index: object.get("i").and_then(Value::as_u64).unwrap_or(0),
                children: object.get("c").map(rich_parts).unwrap_or_default(),
                branches,
            }]
        }
        _ => Vec::new(),
    }
}

/// A rich message's parts in the active locale, found by its English [`rich_key`]; the key's
/// own text when no such message exists.
pub fn t_parts(key: &str) -> Vec<Rich> {
    let cached = read(|active| {
        let rich = active?.rich.as_ref()?;
        Some(rich.get(key).cloned().unwrap_or_else(|| vec![Rich::Text(key.to_owned())]))
    });
    if let Some(parts) = cached {
        return parts;
    }
    write(|active| {
        let active = active.get_or_insert_with(|| Active {
            locale: "en",
            messages: HashMap::new(),
            rich: None,
        });
        let messages = &active.messages;
        let rich = active.rich.get_or_insert_with(|| {
            catalog("en")
                .into_iter()
                .filter(|(_, source)| source.is_array())
                .map(|(hash, source)| {
                    let english = rich_parts(&source);
                    let parts = messages.get(&hash).map(rich_parts).unwrap_or_else(|| english.clone());
                    (rich_key(&english), parts)
                })
                .collect()
        });
        rich.get(key).cloned().unwrap_or_else(|| vec![Rich::Text(key.to_owned())])
    })
}

/// A rich message as plain text: `values[i - 1]` for `{i}`, elements as their text, and a
/// `Branch` as its `branch` alternative when it has one.
pub fn t_text(key: &str, values: &[&str], branch: Option<&str>) -> String {
    fn flatten(parts: &[Rich], values: &[&str], branch: Option<&str>, out: &mut String) {
        for part in parts {
            match part {
                Rich::Text(text) => out.push_str(text),
                Rich::Value(index) => {
                    let value = (*index as usize).checked_sub(1).and_then(|i| values.get(i));
                    out.push_str(value.copied().unwrap_or_default());
                }
                Rich::Element { children, branches, .. } => {
                    let chosen = branch
                        .and_then(|b| branches.iter().find(|(name, _)| name == b))
                        .map_or(children, |(_, content)| content);
                    flatten(chosen, values, branch, out);
                }
            }
        }
    }
    let mut out = String::new();
    flatten(&t_parts(key), values, branch, &mut out);
    out
}

/// A rich message as text with its slots filled: an element whose tag is a slot name
/// (`<WorkingTimer/>`) becomes that slot's text, a value (`{1}`) the slot named by its index;
/// other elements keep their own text.
pub fn t_fill(key: &str, slots: &[(&str, &str)]) -> String {
    fn flatten(parts: &[Rich], slots: &[(&str, &str)], out: &mut String) {
        let slot = |name: &str| slots.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        for part in parts {
            match part {
                Rich::Text(text) => out.push_str(text),
                Rich::Value(index) => out.push_str(slot(&index.to_string()).unwrap_or_default()),
                Rich::Element { tag, children, .. } => match slot(tag) {
                    Some(value) => out.push_str(value),
                    None => flatten(children, slots, out),
                },
            }
        }
    }
    let mut out = String::new();
    flatten(&t_parts(key), slots, &mut out);
    out
}

#[cfg(test)]
mod tests;
