//! UI copy in the user's language, from the web app's gt catalogs (`apps/web/src/i18n`), keyed
//! by the English source text so call sites stay readable: `t("Settle thread")`. Only English
//! and the active locale are parsed, on first use.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::RwLock;

include!(concat!(env!("OUT_DIR"), "/i18n.rs"));

pub const SUPPORTED: [&str; 11] = ["en", "de", "es", "fr", "ja", "ko", "pl", "pt-BR", "ru", "sv", "zh"];

static ACTIVE: RwLock<Option<(String, HashMap<String, String>)>> = RwLock::new(None);

fn catalog(locale: &str) -> HashMap<String, Value> {
    CATALOGS
        .iter()
        .find(|(name, _)| *name == locale)
        .and_then(|(_, bytes)| serde_json::from_slice(bytes).ok())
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

/// Activates a locale; English needs no table. Returns whether it changed.
pub fn set_locale(locale: &str) -> bool {
    if ACTIVE.read().unwrap().as_ref().is_some_and(|(l, _)| l == locale) {
        return false;
    }
    let table = if locale == "en" {
        HashMap::new()
    } else {
        let english = catalog("en");
        let translated = catalog(locale);
        let mut table = HashMap::with_capacity(english.len());
        for (hash, source) in english {
            if let (Value::String(source), Some(Value::String(text))) = (source, translated.get(&hash))
                && source != *text
            {
                table.entry(source).or_insert_with(|| text.clone());
            }
        }
        table
    };
    *ACTIVE.write().unwrap() = Some((locale.to_owned(), table));
    true
}

/// The active locale's text for an English source string, or the source itself.
pub fn t(source: &str) -> String {
    ACTIVE
        .read()
        .unwrap()
        .as_ref()
        .and_then(|(_, table)| table.get(source).cloned())
        .unwrap_or_else(|| source.to_owned())
}

/// `t` with ICU arguments: `{name}` substitutions and `{count, plural, one {...} other {...}}`.
pub fn t_with(source: &str, args: &[(&str, &str)]) -> String {
    format_icu(&t(source), args)
}

fn format_icu(message: &str, args: &[(&str, &str)]) -> String {
    let chars: Vec<char> = message.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '{' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let Some(end) = matching_brace(&chars, i) else {
            out.extend(&chars[i..]);
            break;
        };
        let inner: String = chars[i + 1..end].iter().collect();
        out.push_str(&argument(&inner, args));
        i = end + 1;
    }
    out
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

fn argument(inner: &str, args: &[(&str, &str)]) -> String {
    let mut parts = inner.splitn(3, ',').map(str::trim);
    let name = parts.next().unwrap_or("");
    let value = args.iter().find(|(key, _)| *key == name).map(|(_, v)| *v);
    match (parts.next(), parts.next()) {
        (Some("plural"), Some(cases)) => {
            let count: f64 = value.and_then(|v| v.parse().ok()).unwrap_or(0.);
            let pick = |key: &str| plural_case(cases, key);
            let exact = pick(&format!("={count}"));
            let category = if count == 1. { "one" } else { "other" };
            let chosen = exact.or_else(|| pick(category)).or_else(|| pick("other")).unwrap_or_default();
            format_icu(&chosen.replace('#', value.unwrap_or("")), args)
        }
        _ => value.map(str::to_owned).unwrap_or_else(|| format!("{{{inner}}}")),
    }
}

fn plural_case(cases: &str, key: &str) -> Option<String> {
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

/// Applies the saved `language` client setting ("system" follows the host).
pub fn apply(prefs: &crate::prefs::Prefs) -> bool {
    let language = crate::ui::settings::client_value(prefs, "language");
    set_locale(resolve(language.as_str().unwrap_or("en"), &system_locales()))
}

#[cfg(test)]
mod tests {
    use super::{format_icu, resolve, set_locale, t};

    #[test]
    fn resolves_like_the_web() {
        let system = |tags: &[&str]| tags.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
        assert_eq!(resolve("de", &[]), "de");
        assert_eq!(resolve("system", &system(&["fr_CA"])), "fr");
        assert_eq!(resolve("system", &system(&["pt_BR"])), "pt-BR");
        assert_eq!(resolve("system", &system(&["pt_PT"])), "en");
        assert_eq!(resolve("system", &system(&["zh_TW", "ja"])), "ja");
    }

    #[test]
    fn formats_icu_arguments() {
        assert_eq!(format_icu("Thread on {machine}", &[("machine", "mini")]), "Thread on mini");
        let plural = "{count, plural, one {# file} other {# files}}";
        assert_eq!(format_icu(plural, &[("count", "1")]), "1 file");
        assert_eq!(format_icu(plural, &[("count", "3")]), "3 files");
    }

    #[test]
    fn translates_from_the_web_catalogs() {
        set_locale("de");
        assert_eq!(t("Thread on {machine}"), "Thread auf {machine}");
        set_locale("en");
        assert_eq!(t("Thread on {machine}"), "Thread on {machine}");
    }
}
