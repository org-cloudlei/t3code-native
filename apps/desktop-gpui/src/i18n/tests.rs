use super::{Rich, format_icu, gt_hash, long_date, number_text, ordinal, plural, resolve, set_locale, t, t_ctx, t_parts, t_text};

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
fn hashes_like_gt() {
    assert_eq!(gt_hash("Thread on {machine}", None, "ICU"), "0001ae5846061bb6");
    assert_eq!(gt_hash("Remote", Some("machine location"), "ICU"), "29524012f9662efd");
}

#[test]
fn formats_icu_arguments() {
    assert_eq!(format_icu("Thread on {machine}", &[("machine", "mini")], "en"), "Thread on mini");
    let files = "{count, plural, one {# file} other {# files}}";
    assert_eq!(format_icu(files, &[("count", "1")], "en"), "1 file");
    assert_eq!(format_icu(files, &[("count", "1234")], "en"), "1,234 files");
    assert_eq!(format_icu(files, &[("count", "1234")], "de"), "1.234 files");
    let exact = "{count, plural, =0 {none} one {one} other {#}}";
    assert_eq!(format_icu(exact, &[("count", "0")], "en"), "none");
    let kind = "{kind, select, pr {Pull request} mr {Merge request} other {Change}}";
    assert_eq!(format_icu(kind, &[("kind", "mr")], "en"), "Merge request");
    assert_eq!(format_icu(kind, &[("kind", "x")], "en"), "Change");
    // Counts a call site already wrote in the locale's format select like the raw number.
    let rows = "{count, plural, one {# строка} few {# строки} many {# строк} other {# строки}}";
    assert_eq!(format_icu(rows, &[("count", "1\u{a0}234")], "ru"), "1\u{a0}234 строки");
    assert_eq!(format_icu(rows, &[("count", "1231")], "ru"), "1\u{a0}231 строка");
    let total = "{count, plural, one {{count} file} other {{count} files}}";
    assert_eq!(format_icu(total, &[("count", "12345")], "de"), "12.345 files");
    assert_eq!(format_icu(total, &[("count", "12.345")], "de"), "12.345 files");
    let tries = "{count, selectordinal, one {{count}st try} two {{count}nd try} few {{count}rd try} other {{count}th try}}";
    assert_eq!(format_icu(tries, &[("count", "22")], "en"), "22nd try");
    assert_eq!(format_icu(tries, &[("count", "13")], "en"), "13th try");
    assert_eq!(format_icu("''{name}'' is too big, '{not}' an argument", &[("name", "a.png")], "en"), "'a.png' is too big, {not} an argument");
}

/// Reference values from `Intl.PluralRules` in Node 24.
#[test]
fn plural_categories_match_intl() {
    let values = ["0", "1", "2", "3", "4", "5", "11", "12", "14", "21", "22", "25", "101", "111", "1000000", "1.5", "2.0"];
    let expected = [
        ("en", "other,one,other,other,other,other,other,other,other,other,other,other,other,other,other,other,other"),
        ("es", "other,one,other,other,other,other,other,other,other,other,other,other,other,other,many,other,other"),
        ("fr", "one,one,other,other,other,other,other,other,other,other,other,other,other,other,many,one,other"),
        ("ja", "other,other,other,other,other,other,other,other,other,other,other,other,other,other,other,other,other"),
        ("pl", "many,one,few,few,few,many,many,many,many,many,few,many,many,many,many,other,few"),
        ("pt-BR", "one,one,other,other,other,other,other,other,other,other,other,other,other,other,many,one,other"),
        ("ru", "many,one,few,few,few,many,many,many,many,one,few,many,one,many,many,other,few"),
        ("sv", "other,one,other,other,other,other,other,other,other,other,other,other,other,other,other,other,other"),
    ];
    for (locale, categories) in expected {
        let got: Vec<&str> = values.iter().map(|v| plural(locale, v)).collect();
        assert_eq!(got.join(","), categories, "{locale}");
    }
    let ordinals = ["1", "2", "3", "4", "11", "12", "13", "21", "22", "23", "101"];
    for (locale, categories) in [
        ("en", "one,two,few,other,other,other,other,one,two,few,one"),
        ("sv", "one,one,other,other,other,other,other,one,one,other,one"),
        ("fr", "one,other,other,other,other,other,other,other,other,other,other"),
    ] {
        let got: Vec<&str> = ordinals.iter().map(|v| ordinal(locale, v)).collect();
        assert_eq!(got.join(","), categories, "{locale}");
    }
}

/// Reference values from `Intl.NumberFormat` and `Intl.DateTimeFormat` in Node 24.
#[test]
fn numbers_and_dates_match_intl() {
    let cases = [
        ("en", "1,234|12,345|1,234,567|-9,876.5|999"),
        ("de", "1.234|12.345|1.234.567|-9.876,5|999"),
        ("es", "1234|12.345|1.234.567|-9876,5|999"),
        ("fr", "1\u{202f}234|12\u{202f}345|1\u{202f}234\u{202f}567|-9\u{202f}876,5|999"),
        ("pl", "1234|12\u{a0}345|1\u{a0}234\u{a0}567|-9876,5|999"),
        ("ru", "1\u{a0}234|12\u{a0}345|1\u{a0}234\u{a0}567|-9\u{a0}876,5|999"),
        ("sv", "1\u{a0}234|12\u{a0}345|1\u{a0}234\u{a0}567|\u{2212}9\u{a0}876,5|999"),
    ];
    for (locale, expected) in cases {
        let got: Vec<String> = ["1234", "12345", "1234567", "-9876.5", "999"].iter().map(|n| number_text(n, locale)).collect();
        assert_eq!(got.join("|"), expected, "{locale}");
    }
    for (locale, expected) in [
        ("en", "December 1, 2026|March 9, 2026"),
        ("de", "1. Dezember 2026|9. März 2026"),
        ("es", "1 de diciembre de 2026|9 de marzo de 2026"),
        ("fr", "1 décembre 2026|9 mars 2026"),
        ("ja", "2026年12月1日|2026年3月9日"),
        ("ko", "2026년 12월 1일|2026년 3월 9일"),
        ("pl", "1 grudnia 2026|9 marca 2026"),
        ("pt-BR", "1 de dezembro de 2026|9 de março de 2026"),
        ("ru", "1 декабря 2026 г.|9 марта 2026 г."),
        ("sv", "1 december 2026|9 mars 2026"),
    ] {
        set_locale(locale);
        assert_eq!(format!("{}|{}", long_date(2026, 12, 1), long_date(2026, 3, 9)), expected, "{locale}");
    }
    set_locale("en");
}

#[test]
fn finds_plain_jsx_messages() {
    set_locale("de");
    assert_ne!(super::t_jsx("No projects yet"), "No projects yet");
    set_locale("en");
    assert_eq!(super::t_jsx("No projects yet"), "No projects yet");
}

#[test]
fn translates_from_the_web_catalogs() {
    set_locale("de");
    assert_eq!(t("Thread on {machine}"), "Thread auf {machine}");
    assert_eq!(t_ctx("Remote", "machine location"), t_ctx("Remote", "machine location"));
    assert_eq!(t_parts("Replay in {1}"), vec![Rich::Text("Abspielen in ".into()), Rich::Value(1)]);
    assert_eq!(t_text("Replay in {1}", &["Laptop"], None), "Abspielen in Laptop");
    assert_eq!(t_text("Copy <Branch>PR</Branch> number", &[], Some("cr")), "Änderungsanfrage-Nummer kopieren");
    assert_eq!(t_text("Copy <Branch>PR</Branch> number", &[], None), "PR-Nummer kopieren");
    set_locale("en");
    assert_eq!(t("Thread on {machine}"), "Thread on {machine}");
    assert_eq!(t_text("Copy <Branch>PR</Branch> number", &[], Some("mr")), "Copy MR number");
    assert_eq!(t_text("Not a catalog message", &[], None), "Not a catalog message");
    assert_eq!(super::t_fill("Working for <WorkingTimer/>", &[("WorkingTimer", "5s")]), "Working for 5s");
    set_locale("de");
    assert_eq!(super::t_fill("Working for <WorkingTimer/>", &[("WorkingTimer", "5s")]), "Arbeitet seit 5s");
    set_locale("en");
}

/// Every literal handed to the lookups is a message the web's catalog has, so a call site that
/// drifted from the web's wording fails here instead of silently staying English.
#[test]
fn every_call_site_names_a_catalog_message() {
    use serde_json::Value;
    let english = super::catalog("en");
    let rich: std::collections::HashSet<String> = english
        .values()
        .filter(|v| v.is_array())
        .map(|v| super::rich_key(&super::rich_parts(v)))
        .collect();
    let mut missing = Vec::new();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") || path.ends_with("i18n/tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            for call in calls(&text) {
                let found = match call.function {
                    "t_parts" | "t_text" | "t_fill" | "rich_ranges" | "rich_links" => rich.contains(&call.source),
                    "t_jsx" | "t_jsx_ctx" => english
                        .get(&gt_hash(&call.source, call.context.as_deref(), "JSX"))
                        .is_some_and(|v| super::plain_text(v).is_some()),
                    _ => matches!(english.get(&gt_hash(&call.source, call.context.as_deref(), "ICU")), Some(Value::String(_))),
                };
                if !found {
                    missing.push(format!("{}: {}({:?}{})", path.display(), call.function, call.source, call.context.map(|c| format!(", {c:?}")).unwrap_or_default()));
                }
            }
        }
    }
    assert!(missing.is_empty(), "not in apps/web/src/i18n/translations/en.json:\n{}", missing.join("\n"));
}

struct Call {
    function: &'static str,
    source: String,
    context: Option<String>,
}

/// `t("…")`, `t_with("…"`, `t_ctx("…", "…")`, `t_ctx_with(…)`, `t_parts("…")` and `t_text("…"`
/// calls whose message is a string literal.
fn calls(text: &str) -> Vec<Call> {
    const FUNCTIONS: [&str; 11] = [
        "t_ctx_with", "t_jsx_ctx", "rich_ranges", "rich_links", "t_parts", "t_with", "t_text", "t_fill", "t_jsx", "t_ctx", "t",
    ];
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        let function = FUNCTIONS
            .iter()
            .find(|f| boundary && text[i..].starts_with(&format!("{f}(")))
            .copied();
        let Some(function) = function else {
            i += 1;
            continue;
        };
        let mut at = i + function.len() + 1;
        let Some((source, end)) = literal(text, &mut at) else {
            i += 1;
            continue;
        };
        let context = function.contains("_ctx").then(|| {
            let mut next = end;
            while text[next..].starts_with([' ', '\n', ',']) {
                next += 1;
            }
            literal(text, &mut next).map(|(c, _)| c)
        });
        if let Some(None) = context {
            i = end;
            continue;
        }
        out.push(Call {
            function,
            source,
            context: context.flatten(),
        });
        i = end;
    }
    out
}

/// A plain Rust string literal at `*at` (after whitespace), unescaped, and where it ends.
fn literal(text: &str, at: &mut usize) -> Option<(String, usize)> {
    while text[*at..].starts_with([' ', '\n']) {
        *at += 1;
    }
    let rest = text[*at..].strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => return Some((out, *at + 1 + index + 1)),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\n' => {
                    while rest[chars.clone().next()?.0..].starts_with([' ', '\n']) {
                        chars.next();
                    }
                }
                'u' => {
                    let mut code = String::new();
                    for (_, c) in chars.by_ref() {
                        match c {
                            '{' => {}
                            '}' => break,
                            c => code.push(c),
                        }
                    }
                    out.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}
