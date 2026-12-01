//! Locale helpers the right panel needs beyond `crate::i18n`.

/// `RelativeTime`'s label: "just now", then "5m ago", "3h ago", "2d ago".
pub fn relative_label(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    use crate::i18n::{number, t, t_with};
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let minutes = (now.timestamp_millis() - at.timestamp_millis()).max(0) / 60_000;
    match minutes {
        0 => t("just now"),
        1..=59 => t_with("{count}m ago", &[("count", &number(minutes))]),
        60..=1439 => t_with("{count}h ago", &[("count", &number(minutes / 60))]),
        _ => t_with("{count}d ago", &[("count", &number(minutes / 1440))]),
    }
}

/// `Date.toLocaleDateString(locale)`: the numeric calendar date in the active locale.
pub fn short_date(year: u32, month: u32, day: u32) -> String {
    match crate::i18n::locale() {
        "de" => format!("{day}.{month}.{year}"),
        "es" => format!("{day}/{month}/{year}"),
        "fr" | "pt-BR" => format!("{day:02}/{month:02}/{year}"),
        "ru" => format!("{day:02}.{month:02}.{year}"),
        "pl" => format!("{day}.{month:02}.{year}"),
        "sv" => format!("{year}-{month:02}-{day:02}"),
        "ja" | "zh" => format!("{year}/{month}/{day}"),
        "ko" => format!("{year}. {month}. {day}."),
        _ => format!("{month}/{day}/{year}"),
    }
}
