//! Dates, times, lists and language names as Electron's `Intl` writes them, from `intl.json`,
//! which `scripts/sync-intl.mjs` generates from Node's ICU. Timestamps follow the host locale
//! (`apps/web/src/timestampFormat.ts`, `desktopBridge.getSystemLocale()`) and the
//! `timestampFormat` setting; names and the rest follow the locale a call site passes.

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};
use serde_json::{Map, Value};
use std::fmt::Write;
use std::sync::OnceLock;

fn data() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("intl.json")).unwrap_or_default())
}

fn locales() -> Option<&'static Map<String, Value>> {
    data().get("locales")?.as_object()
}

/// The `timestampFormat` client setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimestampFormat {
    #[default]
    Locale,
    Twelve,
    TwentyFour,
}

impl TimestampFormat {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("12-hour") => Self::Twelve,
            Some("24-hour") => Self::TwentyFour,
            _ => Self::Locale,
        }
    }

    pub fn of(prefs: &crate::prefs::Prefs) -> Self {
        Self::parse(crate::ui::settings::client_value(prefs, "timestampFormat").as_str())
    }

    /// `hour12`, which "locale" leaves to the locale.
    fn hour12(self) -> Option<bool> {
        match self {
            Self::Locale => None,
            Self::Twelve => Some(true),
            Self::TwentyFour => Some(false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cycle {
    H11,
    H12,
    H23,
}

/// The kinds with a 12- and a 24-hour pattern.
#[derive(Clone, Copy)]
enum Timed {
    Time,
    Full,
    DateTime,
    Hour,
}

impl Timed {
    fn key(self) -> &'static str {
        match self {
            Self::Time => "t",
            Self::Full => "full",
            Self::DateTime => "dt",
            Self::Hour => "hour",
        }
    }

    /// The pattern under a `-u-hc-` extension, for `hour12` unset, `true` and `false`: V8
    /// rewrites some locales' style patterns there (`5 Jan 2026, 9:07` beside `09:07`).
    fn extended(self, cycle: Cycle, hour12: Option<bool>) -> Option<&'static str> {
        const KEYS: [[&str; 6]; 3] = [
            ["t~12u", "t~12t", "t~12f", "t~23u", "t~23t", "t~23f"],
            ["full~12u", "full~12t", "full~12f", "full~23u", "full~23t", "full~23f"],
            ["dt~12u", "dt~12t", "dt~12f", "dt~23u", "dt~23t", "dt~23f"],
        ];
        let row = match self {
            Self::Time => 0,
            Self::Full => 1,
            Self::DateTime => 2,
            Self::Hour => return None,
        };
        let column = match hour12 {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        } + if cycle == Cycle::H23 { 3 } else { 0 };
        Some(KEYS[row][column])
    }
}

/// `Intl.DateTimeFormat` option sets without an hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateStyle {
    /// `{ year, month, day: "numeric" }`, `toLocaleDateString()`.
    Numeric,
    /// `{ month: "numeric", day: "numeric" }`.
    NumericMonthDay,
    /// `{ day: "numeric", month: "long", year: "numeric" }`.
    Long,
    /// `{ month: "short", day: "numeric", year: "numeric" }`.
    Medium,
    /// `{ month: "short", day: "numeric" }`.
    ShortMonthDay,
    /// `{ month: "long", year: "numeric" }`, a calendar's caption.
    MonthYear,
}

impl DateStyle {
    fn key(self) -> &'static str {
        match self {
            Self::Numeric => "ymd",
            Self::NumericMonthDay => "md",
            Self::Long => "long",
            Self::Medium => "med",
            Self::ShortMonthDay => "dm",
            Self::MonthYear => "cap",
        }
    }
}

/// A locale tag resolved to its table entry, ICU-style: the tag, then without its script, then
/// the script, then the language; English for a language the table lacks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Locale {
    entry: &'static str,
    /// A `-u-hc-` extension, as macOS's 12/24-hour switch adds to the host locale.
    cycle: Option<Cycle>,
}

fn table_key(name: &str) -> Option<&'static str> {
    locales()?.get_key_value(name).map(|(key, _)| key.as_str())
}

/// A tag's language, script and region subtags, case-normalized, and its `-u-` keywords.
struct Subtags<'a> {
    language: String,
    script: Option<String>,
    region: Option<String>,
    keywords: &'a str,
}

fn subtags(tag: &str) -> Subtags<'_> {
    let (base, keywords) = tag.split_once("-u-").unwrap_or((tag, ""));
    let mut parts = base.split(['-', '_']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    let (mut script, mut region) = (None, None);
    for part in parts {
        let alphabetic = part.bytes().all(|b| b.is_ascii_alphabetic());
        if part.len() == 4 && alphabetic && script.is_none() && region.is_none() {
            script = Some(part[..1].to_ascii_uppercase() + &part[1..].to_ascii_lowercase());
        } else if region.is_none()
            && ((part.len() == 2 && alphabetic) || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())))
        {
            region = Some(part.to_ascii_uppercase());
        }
    }
    Subtags { language, script, region, keywords }
}

impl Locale {
    fn of(tag: &str) -> Self {
        // UI languages and table keys are already canonical: no allocation for them.
        if let Some(entry) = table_key(tag) {
            return Self { entry, cycle: None };
        }
        if let Some((language, region)) = tag.split_once('-')
            && region.len() == 2
            && region.bytes().all(|b| b.is_ascii_uppercase())
            && language.bytes().all(|b| b.is_ascii_lowercase())
        {
            return Self { entry: table_key(language).unwrap_or("en"), cycle: None };
        }
        let parts = subtags(tag);
        let cycle = parts.keywords.split('-').collect::<Vec<_>>().windows(2).find(|pair| pair[0] == "hc").and_then(
            |pair| match pair[1] {
                "h11" => Some(Cycle::H11),
                "h12" => Some(Cycle::H12),
                "h23" | "h24" => Some(Cycle::H23),
                _ => None,
            },
        );
        let language = parts.language.as_str();
        let with = |subtag: &Option<String>| subtag.as_ref().map(|s| format!("{language}-{s}"));
        let full = match (&parts.script, &parts.region) {
            (Some(script), Some(region)) => Some(format!("{language}-{script}-{region}")),
            _ => None,
        };
        let entry = [full, with(&parts.region), with(&parts.script), Some(language.to_owned())]
            .iter()
            .flatten()
            .find_map(|candidate| table_key(candidate))
            .unwrap_or("en");
        Self { entry, cycle }
    }

    fn field(self, key: &str) -> Option<&'static Value> {
        let locales = locales()?;
        let mut name = self.entry;
        for _ in 0..8 {
            let entry = locales.get(name)?.as_object()?;
            if let Some(value) = entry.get(key) {
                return Some(value);
            }
            let parent = entry.get("^").and_then(Value::as_str).or_else(|| name.split_once('-').map(|(l, _)| l));
            match parent {
                Some(parent) => name = parent,
                None => break,
            }
        }
        match key {
            "LLLL" => self.field("MMMM"),
            "LLL" => self.field("MMM"),
            _ => None,
        }
    }

    fn text(self, key: &str, index: usize) -> &'static str {
        self.field(key).and_then(|list| list.get(index)).and_then(Value::as_str).unwrap_or_default()
    }

    /// Whether `hour: "numeric"` reads on a 12-hour clock here.
    fn twelve_hour(self) -> bool {
        match self.cycle {
            Some(cycle) => cycle != Cycle::H23,
            None => self.field("hc").and_then(Value::as_u64) == Some(12),
        }
    }

    fn timed(self, kind: Timed, hour12: Option<bool>) -> &'static str {
        let twelve = hour12.unwrap_or_else(|| self.twelve_hour());
        let base = self.text(kind.key(), if twelve { 0 } else { 1 });
        let variant = self.cycle.and_then(|cycle| kind.extended(cycle, hour12)).and_then(|key| self.field(key));
        match variant.and_then(Value::as_str) {
            Some(pattern) if pattern != "=" => pattern,
            _ => base,
        }
    }

    /// The hour cycle a pattern of this locale resolves to (`resolvedOptions().hourCycle`).
    fn resolved_cycle(pattern: &str) -> Cycle {
        if pattern.contains("{K") {
            Cycle::H11
        } else if pattern.contains("{h") {
            Cycle::H12
        } else {
            Cycle::H23
        }
    }

    /// `force`: an explicit `hourCycle` option, which renumbers a 12-hour pattern's hours.
    fn fill(self, pattern: &str, at: NaiveDateTime, force: Option<Cycle>, whole_hour: bool) -> String {
        let mut out = String::with_capacity(pattern.len() + 16);
        let mut rest = pattern;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let Some(close) = rest[open..].find('}').map(|c| open + c) else {
                break;
            };
            let key = match (&rest[open + 1..close], force) {
                ("h", Some(Cycle::H11)) => "K",
                ("hh", Some(Cycle::H11)) => "KK",
                ("K", Some(Cycle::H12)) => "h",
                ("KK", Some(Cycle::H12)) => "hh",
                (key, _) => key,
            };
            let hour = at.hour();
            let twelve = (hour + 11) % 12 + 1;
            let _ = match key {
                "y" => write!(out, "{}", at.year()),
                "M" => write!(out, "{}", at.month()),
                "MM" => write!(out, "{:02}", at.month()),
                "d" => write!(out, "{}", at.day()),
                "dd" => write!(out, "{:02}", at.day()),
                "h" => write!(out, "{twelve}"),
                "hh" => write!(out, "{twelve:02}"),
                "K" => write!(out, "{}", hour % 12),
                "KK" => write!(out, "{:02}", hour % 12),
                "H" => write!(out, "{hour}"),
                "HH" => write!(out, "{hour:02}"),
                "m" => write!(out, "{}", at.minute()),
                "mm" => write!(out, "{:02}", at.minute()),
                "s" => write!(out, "{}", at.second()),
                "ss" => write!(out, "{:02}", at.second()),
                "a" | "b" => {
                    let periods = self.field(key).and_then(Value::as_array);
                    let index = if periods.is_some_and(|p| p.len() == 24) { hour as usize } else { usize::from(hour >= 12) };
                    out.write_str(periods.and_then(|p| p.get(index)?.as_str()).unwrap_or_default())
                }
                months => out.write_str(self.text(months, at.month0() as usize)),
            };
            if whole_hour && matches!(key, "H" | "HH") {
                out.push_str(":00");
            }
            rest = &rest[close + 1..];
        }
        out.push_str(rest);
        out
    }

    fn date(self, style: DateStyle, date: NaiveDate) -> String {
        let pattern = self.field(style.key()).and_then(Value::as_str).unwrap_or_default();
        self.fill(pattern, date.and_time(NaiveTime::MIN), None, false)
    }
}

/// `new Intl.Locale(tag).getWeekInfo().firstDay`: by the tag's region, else its language's
/// likely one.
fn week_start(tag: &str) -> Weekday {
    let parts = subtags(tag);
    let likely = || data().get("likelyRegions")?.get(parts.language.as_str())?.as_str();
    let region = parts.region.as_deref().or_else(likely);
    let listed = |day: &str| {
        let regions = data().get("firstDays").and_then(|d| d.get(day)).and_then(Value::as_str);
        region.is_some_and(|region| regions.unwrap_or_default().split(' ').any(|r| r == region))
    };
    if listed("7") {
        Weekday::Sun
    } else if listed("6") {
        Weekday::Sat
    } else if listed("5") {
        Weekday::Fri
    } else {
        Weekday::Mon
    }
}

/// The host locale as Electron's `ElectronApp.systemLocale` reports it, with
/// `resolveTimestampLocale`'s check; `en-US` (packaged Electron's `Intl` default) otherwise.
struct System {
    tag: String,
    locale: Locale,
    week_start: Weekday,
}

impl System {
    fn of(tag: String) -> Self {
        Self { locale: Locale::of(&tag), week_start: week_start(&tag), tag }
    }
}

fn system() -> &'static System {
    #[cfg(test)]
    if let Some(system) = tests::SYSTEM.with(std::cell::Cell::get) {
        return system;
    }
    static SYSTEM: OnceLock<System> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        // Tests format for en-US unless one names a host (`tests::host`).
        let (identifier, cycle) = if cfg!(test) { ("en-US".into(), None) } else { host::locale() };
        let tag = system_tag(&identifier, cycle).filter(|tag| well_formed(tag));
        System::of(tag.unwrap_or_else(|| "en-US".into()))
    })
}

/// `toSystemLocaleTag`: `_` as `-`, a macOS `rg=` region override in place of the region, and
/// the forced hour cycle as `-u-hc-`.
fn system_tag(identifier: &str, cycle: Option<&str>) -> Option<String> {
    let (base, keywords) = identifier.split_once('@').unwrap_or((identifier, ""));
    let override_region = keywords.split(';').find_map(|keyword| {
        let value = keyword.strip_prefix("rg=")?.to_ascii_uppercase();
        let region = value.strip_suffix("ZZZZ")?;
        let valid = (region.len() == 2 && region.bytes().all(|b| b.is_ascii_alphabetic()))
            || (region.len() == 3 && region.bytes().all(|b| b.is_ascii_digit()));
        valid.then(|| region.to_owned())
    });
    let mut subtags: Vec<String> = base.split(['-', '_']).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    let language = subtags.first_mut()?;
    *language = language.to_ascii_lowercase();
    for subtag in subtags.iter_mut().skip(1) {
        *subtag = match subtag.len() {
            2 => subtag.to_ascii_uppercase(),
            4 if subtag.bytes().all(|b| b.is_ascii_alphabetic()) => {
                subtag[..1].to_ascii_uppercase() + &subtag[1..].to_ascii_lowercase()
            }
            _ => subtag.to_ascii_lowercase(),
        };
    }
    if let Some(region) = override_region {
        let at = subtags.iter().skip(1).position(|s| s.len() == 2 || s.bytes().all(|b| b.is_ascii_digit()));
        match at {
            Some(index) => subtags[index + 1] = region,
            None => {
                let after_script = 1 + usize::from(subtags.get(1).is_some_and(|s| s.len() == 4));
                subtags.insert(after_script.min(subtags.len()), region);
            }
        }
    }
    let mut tag = subtags.join("-");
    if let Some(cycle) = cycle {
        tag.push_str("-u-hc-");
        tag.push_str(cycle);
    }
    Some(tag)
}

/// What `Intl.DateTimeFormat.supportedLocalesOf` accepts: BCP 47 subtags.
fn well_formed(tag: &str) -> bool {
    let mut subtags = tag.split('-');
    let language = subtags.next().unwrap_or_default();
    let language_ok = matches!(language.len(), 2 | 3 | 5..=8) && language.bytes().all(|b| b.is_ascii_alphabetic());
    language_ok && subtags.all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

mod host {
    /// The OS locale identifier and a forced hour cycle (`h12`/`h23`).
    #[cfg(target_os = "macos")]
    pub fn locale() -> (String, Option<&'static str>) {
        use objc2_foundation::{NSLocale, NSString, NSUserDefaults};
        let identifier = NSLocale::currentLocale().localeIdentifier().to_string();
        let defaults = NSUserDefaults::standardUserDefaults();
        let cycle = if defaults.boolForKey(&NSString::from_str("AppleICUForce24HourTime")) {
            Some("h23")
        } else if defaults.boolForKey(&NSString::from_str("AppleICUForce12HourTime")) {
            Some("h12")
        } else {
            None
        };
        (identifier, cycle)
    }

    #[cfg(target_os = "windows")]
    pub fn locale() -> (String, Option<&'static str>) {
        let mut name = [0u16; 85];
        // SAFETY: the buffer is LOCALE_NAME_MAX_LENGTH wide; the call writes at most that.
        let len = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut name) };
        let len = usize::try_from(len).unwrap_or(0).saturating_sub(1);
        (String::from_utf16_lossy(&name[..len.min(name.len())]), None)
    }

    /// `LC_ALL`, `LC_TIME` or `LANG` without its codeset, else Chromium's own locale (ICU's
    /// default: `LC_ALL`, `LC_MESSAGES`, `LANG`).
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn locale() -> (String, Option<&'static str>) {
        let var = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
        let usable = |value: String| {
            let id = value.split('.').next().unwrap_or_default().to_owned();
            (!id.is_empty() && id != "C" && id != "POSIX").then_some(id)
        };
        let time = var("LC_ALL").or_else(|| var("LC_TIME")).or_else(|| var("LANG")).and_then(usable);
        let chromium = || var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).and_then(usable);
        (time.or_else(chromium).unwrap_or_else(|| "en-US".into()), None)
    }
}

/// A wall-clock time in the viewer's zone, from an ISO timestamp (`parseTimestampDate`).
pub fn local(iso: &str) -> Option<NaiveDateTime> {
    let at = chrono::DateTime::parse_from_rfc3339(iso).ok()?;
    Some(at.with_timezone(&chrono::Local).naive_local())
}

/// A wall-clock time in the viewer's zone, from epoch milliseconds.
pub fn local_ms(ms: i64) -> Option<NaiveDateTime> {
    chrono::DateTime::from_timestamp_millis(ms).map(|at| at.with_timezone(&chrono::Local).naive_local())
}

/// The viewer's wall clock now.
pub fn now() -> NaiveDateTime {
    chrono::Local::now().naive_local()
}

/// `resolveHour12`: whether the host locale and setting write a 12-hour clock.
pub fn hour12(format: TimestampFormat) -> bool {
    format.hour12().unwrap_or_else(|| system().locale.twelve_hour())
}

/// Whether `tag` writes `hour: "numeric"` on a 12-hour clock by default.
pub fn twelve_hour_clock(tag: &str) -> bool {
    Locale::of(tag).twelve_hour()
}

/// `formatShortTimestamp` / `formatTime`: `9:05 AM`, `09:05`.
pub fn short_timestamp(at: NaiveDateTime, format: TimestampFormat) -> String {
    let locale = system().locale;
    locale.fill(locale.timed(Timed::Time, format.hour12()), at, None, false)
}

/// `formatShortTimestamp(…, locale)`: another locale's words, on the host locale's clock when
/// the setting leaves the clock to the locale; `None` is the host locale.
pub fn short_timestamp_in(at: NaiveDateTime, format: TimestampFormat, tag: Option<&str>) -> String {
    short_timestamp_with(system(), at, format, tag)
}

fn short_timestamp_with(system: &System, at: NaiveDateTime, format: TimestampFormat, tag: Option<&str>) -> String {
    let Some(tag) = tag.filter(|tag| *tag != system.tag) else {
        let locale = system.locale;
        return locale.fill(locale.timed(Timed::Time, format.hour12()), at, None, false);
    };
    let locale = Locale::of(tag);
    let (hour12, force) = match format.hour12() {
        Some(hour12) => (hour12, None),
        None => {
            let cycle = Locale::resolved_cycle(system.locale.timed(Timed::Time, None));
            (cycle != Cycle::H23, Some(cycle))
        }
    };
    locale.fill(locale.timed(Timed::Time, Some(hour12)), at, force, false)
}

/// `formatTimeOfDay`: a schedule's `H:MM` or `HH:MM` wall-clock time.
pub fn time_of_day(time: &str, format: TimestampFormat) -> String {
    let Some((hour, minute)) = time.split_once(':') else {
        return time.to_owned();
    };
    let digits = |s: &str, lengths: &[usize]| lengths.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(hour, &[1, 2]) || !digits(minute, &[2]) {
        return time.to_owned();
    }
    let minutes = hour.parse::<u32>().unwrap_or(0) * 60 + minute.parse::<u32>().unwrap_or(0);
    let wall = NaiveTime::from_hms_opt(minutes / 60 % 24, minutes % 60, 0).unwrap_or(NaiveTime::MIN);
    short_timestamp(NaiveDate::MIN.and_time(wall), format)
}

/// `formatFullTimestamp`: `toLocaleString`, `3/5/2026, 9:07:08 PM`.
pub fn full_timestamp(at: NaiveDateTime, format: TimestampFormat) -> String {
    let locale = system().locale;
    locale.fill(locale.timed(Timed::Full, format.hour12()), at, None, false)
}

/// `formatDateTimeTimestamp`: `{ dateStyle: "medium", timeStyle: "short" }`.
pub fn date_time_timestamp(at: NaiveDateTime, format: TimestampFormat) -> String {
    let locale = system().locale;
    locale.fill(locale.timed(Timed::DateTime, format.hour12()), at, None, false)
}

fn numeric_date(locale: Locale, at: NaiveDateTime, now: NaiveDateTime) -> String {
    let style = if at.year() == now.year() { DateStyle::NumericMonthDay } else { DateStyle::Numeric };
    locale.date(style, at.date())
}

/// `formatDayAwareTimestamp`: the time today, "yesterday at", else the numeric date before it.
pub fn day_aware_timestamp(at: NaiveDateTime, now: NaiveDateTime, format: TimestampFormat) -> String {
    let time = short_timestamp(at, format);
    match (now.date() - at.date()).num_days() {
        ..=0 => time,
        1 => crate::i18n::t_with("yesterday at {time}", &[("time", &time)]),
        _ => format!("{} {time}", numeric_date(system().locale, at, now)),
    }
}

/// `formatUpcomingTimestamp`: the time today, "tomorrow at", else the numeric date before it.
pub fn upcoming_timestamp(at: NaiveDateTime, now: NaiveDateTime, format: TimestampFormat) -> String {
    let days = (at.date() - now.date()).num_days();
    if days < 0 {
        return day_aware_timestamp(at, now, format);
    }
    let time = short_timestamp(at, format);
    match days {
        0 => time,
        1 => crate::i18n::t_with("tomorrow at {time}", &[("time", &time)]),
        _ => format!("{} {time}", numeric_date(system().locale, at, now)),
    }
}

/// `formatChatTimestampTooltip`: `9:05 AM, 1st December 2026` in English, the UI language's
/// long date elsewhere.
pub fn chat_timestamp_tooltip(at: NaiveDateTime, format: TimestampFormat) -> String {
    let time = short_timestamp(at, format);
    let ui = crate::i18n::locale();
    if ui != "en" {
        let date = Locale::of(ui).date(DateStyle::Long, at.date());
        return crate::i18n::t_ctx_with(
            "{time}, {date}",
            "message time, then its date",
            &[("time", &time), ("date", &date)],
        );
    }
    let day = at.day();
    let suffix = match (day % 100, day % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    let month = Locale::of("en").text("LLLL", at.month0() as usize);
    format!("{time}, {day}{suffix} {month} {}", at.year())
}

/// `weekStartsOn`: the host locale's first day of the week.
pub fn week_starts_on() -> Weekday {
    system().week_start
}

/// A `Date#getDay` index (0 is Sunday) as a weekday.
pub fn sunday_based(day: u64) -> Weekday {
    [Weekday::Sun, Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat]
        [(day % 7) as usize]
}

/// `Intl.DateTimeFormat(tag, { weekday: "short" | "long" })`.
pub fn weekday(day: Weekday, long: bool, tag: &str) -> &'static str {
    let key = if long { "EEEE" } else { "EEE" };
    Locale::of(tag).text(key, day.num_days_from_sunday() as usize)
}

/// A date without a time in `tag`.
pub fn date(style: DateStyle, date: NaiveDate, tag: &str) -> String {
    Locale::of(tag).date(style, date)
}

/// `formatHourShort`'s hour: `3 PM`, or the 2-digit hour as `15:00`.
pub fn hour_short(at: NaiveDateTime, hour12: bool, tag: &str) -> String {
    let locale = Locale::of(tag);
    locale.fill(locale.timed(Timed::Hour, Some(hour12)), at, None, !hour12)
}

fn ui_data(tag: &str) -> Option<&'static Value> {
    data().get("ui")?.get(tag).or_else(|| data().get("ui")?.get("en"))
}

/// `Intl.DisplayNames([tag], { type: "language" }).of(code)` for the codes speech models list.
pub fn language_name(code: &str, tag: &str) -> String {
    let index = data()
        .get("languageCodes")
        .and_then(Value::as_array)
        .and_then(|codes| codes.iter().position(|c| c.as_str() == Some(code)));
    index
        .and_then(|i| ui_data(tag)?.get("languages")?.get(i)?.as_str())
        .unwrap_or(code)
        .to_owned()
}

/// `Intl.ListFormat(tag, { type: "conjunction" })`: "A, B, and C".
pub fn conjunction<S: AsRef<str>>(items: &[S], tag: &str) -> String {
    let separator = |index: usize| {
        ui_data(tag).and_then(|ui| ui.get("list")?.get(index)?.as_str()).unwrap_or(", ")
    };
    // ICU's Spanish "y" is "e" before an /i/ sound: "i…", "hi", "hi…" but not "hia…", "hie…".
    let spanish_e = |next: &str, separator: &'static str| {
        if tag != "es" || separator != " y " {
            return separator;
        }
        let lower = next.to_lowercase();
        let i_sound = lower.starts_with('i')
            || (lower.starts_with("hi") && !lower.starts_with("hia") && !lower.starts_with("hie"));
        if i_sound { " e " } else { separator }
    };
    let mut out = String::new();
    let count = items.len();
    for (index, item) in items.iter().enumerate() {
        let item = item.as_ref();
        if index > 0 {
            let which = match (count, index) {
                (2, _) => 0,
                (_, 1) => 1,
                (_, i) if i == count - 1 => 3,
                _ => 2,
            };
            out.push_str(spanish_e(item, separator(which)));
        }
        out.push_str(item);
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
