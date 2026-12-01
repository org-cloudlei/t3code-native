//! Snooze presets from `packages/client-runtime/src/state/threadSettled.ts`: the `snoozePresets`
//! server setting (by default `after 60m`, `after 180m`, `at today 18:00`, `at tomorrow 09:00`,
//! `at monday 09:00`), plus "Indefinitely".

use chrono::{
    DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone, Timelike, Utc, Weekday,
};

use crate::i18n::intl::{self, TimestampFormat};
use crate::i18n::{number, t, t_ctx, t_with};

pub const INDEFINITE: &str = "9999-12-31T23:59:59.000Z";

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub label: String,
    /// Local wake time shown beside the label.
    pub detail: String,
    pub until: String,
    /// "after" presets count from the moment they are picked, not from when the menu opened.
    pub after_minutes: Option<i64>,
}

impl Preset {
    /// `pickSnoozePreset`: "after" presets resolve again; a wake time that has passed is refused.
    pub fn until_at_pick(&self, now: DateTime<Utc>) -> Option<String> {
        if let Some(minutes) = self.after_minutes {
            return Some(iso_utc(now + Duration::minutes(minutes)));
        }
        let ahead = DateTime::parse_from_rfc3339(&self.until).is_ok_and(|until| until > now);
        ahead.then(|| self.until.clone())
    }
}

/// `SnoozePresetSetting`: a duration from the pick, or a time on a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    After { minutes: i64 },
    At { day: Day, time: NaiveTime },
}

/// `SnoozePresetDay`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Day {
    Today,
    Tomorrow,
    Weekday(Weekday),
}

impl Day {
    pub const ALL: [Day; 9] = [
        Day::Today,
        Day::Tomorrow,
        Day::Weekday(Weekday::Mon),
        Day::Weekday(Weekday::Tue),
        Day::Weekday(Weekday::Wed),
        Day::Weekday(Weekday::Thu),
        Day::Weekday(Weekday::Fri),
        Day::Weekday(Weekday::Sat),
        Day::Weekday(Weekday::Sun),
    ];

    pub fn id(self) -> &'static str {
        match self {
            Day::Today => "today",
            Day::Tomorrow => "tomorrow",
            Day::Weekday(Weekday::Mon) => "monday",
            Day::Weekday(Weekday::Tue) => "tuesday",
            Day::Weekday(Weekday::Wed) => "wednesday",
            Day::Weekday(Weekday::Thu) => "thursday",
            Day::Weekday(Weekday::Fri) => "friday",
            Day::Weekday(Weekday::Sat) => "saturday",
            Day::Weekday(Weekday::Sun) => "sunday",
        }
    }

    pub fn parse(id: &str) -> Option<Day> {
        Day::ALL.into_iter().find(|day| day.id() == id)
    }

    /// The "When" select's label (`whenLabel`): a weekday's long name in the UI language,
    /// capitalized.
    pub fn label(self) -> String {
        match self {
            Day::Today => t("Today"),
            Day::Tomorrow => t("Tomorrow"),
            Day::Weekday(weekday) => {
                let name = intl::weekday(weekday, true, crate::i18n::locale());
                let mut chars = name.chars();
                chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
            }
        }
    }
}

pub const MAX_PRESETS: usize = 8;
pub const MAX_MINUTES: i64 = 30 * 24 * 60;

/// `DEFAULT_SNOOZE_PRESETS`.
pub fn default_settings() -> Vec<Setting> {
    let time = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
    vec![
        Setting::After { minutes: 60 },
        Setting::After { minutes: 180 },
        Setting::At {
            day: Day::Today,
            time: time(18),
        },
        Setting::At {
            day: Day::Tomorrow,
            time: time(9),
        },
        Setting::At {
            day: Day::Weekday(Weekday::Mon),
            time: time(9),
        },
    ]
}

impl Setting {
    /// `snoozePresetId`.
    pub fn id(self) -> String {
        match self {
            Setting::After { minutes } => format!("after:{minutes}"),
            Setting::At { day, time } => format!("at:{}:{}", day.id(), time.format("%H:%M")),
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        match self {
            Setting::After { minutes } => serde_json::json!({"kind": "after", "minutes": minutes}),
            Setting::At { day, time } => serde_json::json!({
                "kind": "at",
                "day": day.id(),
                "time": time.format("%H:%M").to_string(),
            }),
        }
    }

    fn from_json(value: &serde_json::Value) -> Option<Setting> {
        match value.get("kind")?.as_str()? {
            "after" => {
                let minutes = value.get("minutes")?.as_i64()?;
                (1..=MAX_MINUTES)
                    .contains(&minutes)
                    .then_some(Setting::After { minutes })
            }
            "at" => {
                let day = Day::parse(value.get("day")?.as_str()?)?;
                let time = value.get("time")?.as_str()?;
                let valid = time.len() == 5 && time.as_bytes()[2] == b':';
                let time = NaiveTime::parse_from_str(time, "%H:%M").ok().filter(|_| valid)?;
                Some(Setting::At { day, time })
            }
            _ => None,
        }
    }
}

/// The `snoozePresets` server setting, or the defaults while it is missing or malformed.
pub fn settings_from(value: Option<&serde_json::Value>) -> Vec<Setting> {
    let Some(list) = value.and_then(serde_json::Value::as_array) else {
        return default_settings();
    };
    let parsed: Option<Vec<Setting>> = list.iter().map(Setting::from_json).collect();
    match parsed {
        Some(parsed) if parsed.len() <= MAX_PRESETS => parsed,
        _ => default_settings(),
    }
}

/// "In 3 hours", "In 90 minutes", "In 2 days": the largest unit that divides evenly.
pub fn duration_label(minutes: i64) -> String {
    if minutes % (24 * 60) == 0 {
        let count = number(minutes / (24 * 60));
        t_with("{count, plural, one {In {count} day} other {In {count} days}}", &[("count", &count)])
    } else if minutes % 60 == 0 {
        let count = number(minutes / 60);
        t_with("{count, plural, one {In {count} hour} other {In {count} hours}}", &[("count", &count)])
    } else {
        let count = number(minutes);
        t_with("{count, plural, one {In {count} minute} other {In {count} minutes}}", &[("count", &count)])
    }
}

/// `WEEKDAY_LABELS` and `NEXT_WEEKDAY_LABELS`.
fn weekday_label(weekday: Weekday, next: bool) -> String {
    match (weekday, next) {
        (Weekday::Mon, false) => t("Monday"),
        (Weekday::Tue, false) => t("Tuesday"),
        (Weekday::Wed, false) => t("Wednesday"),
        (Weekday::Thu, false) => t("Thursday"),
        (Weekday::Fri, false) => t("Friday"),
        (Weekday::Sat, false) => t("Saturday"),
        (Weekday::Sun, false) => t("Sunday"),
        (Weekday::Mon, true) => t("Next Monday"),
        (Weekday::Tue, true) => t("Next Tuesday"),
        (Weekday::Wed, true) => t("Next Wednesday"),
        (Weekday::Thu, true) => t("Next Thursday"),
        (Weekday::Fri, true) => t("Next Friday"),
        (Weekday::Sat, true) => t("Next Saturday"),
        (Weekday::Sun, true) => t("Next Sunday"),
    }
}

fn days_ahead(day: Day, now: DateTime<Local>) -> i64 {
    match day {
        Day::Today => 0,
        Day::Tomorrow => 1,
        Day::Weekday(weekday) => {
            let ahead = (weekday.num_days_from_sunday() as i64
                - now.weekday().num_days_from_sunday() as i64
                + 7)
                % 7;
            if ahead == 0 { 7 } else { ahead }
        }
    }
}

/// `snoozePresetLabel`: labels follow the actual day gap, so a Monday option on a Sunday
/// reads "Tomorrow".
fn label_for(setting: Setting, ahead: i64) -> String {
    let Setting::At { day, time } = setting else {
        let Setting::After { minutes } = setting else {
            unreachable!()
        };
        return duration_label(minutes);
    };
    match ahead {
        0 => {
            let hour = time.hour();
            if hour < 12 {
                t("This morning")
            } else if hour < 17 {
                t("This afternoon")
            } else {
                t("This evening")
            }
        }
        1 => t("Tomorrow"),
        _ => match day {
            Day::Weekday(Weekday::Mon) => t("Next week"),
            Day::Today | Day::Tomorrow => String::new(),
            Day::Weekday(weekday) => weekday_label(weekday, ahead == 7),
        },
    }
}

/// `resolveSnoozePreset`: the wake time and its labels, or `None` for a time already passed
/// today.
pub fn resolve(setting: Setting, now: DateTime<Local>, format: TimestampFormat) -> Option<Preset> {
    let (wake, ahead, after_minutes) = match setting {
        Setting::After { minutes } => (now + Duration::minutes(minutes), 0, Some(minutes)),
        Setting::At { day, time } => {
            let ahead = days_ahead(day, now);
            let date = now.date_naive() + Duration::days(ahead);
            let wake = Local.from_local_datetime(&date.and_time(time)).earliest()?;
            if wake <= now {
                return None;
            }
            (wake, ahead, None)
        }
    };
    let label = label_for(setting, ahead);
    // Durations and "Next week" don't name the wake day, so a wake on another day shows it.
    let names_day = match setting {
        Setting::At { day, .. } => !(ahead > 1 && day == Day::Weekday(Weekday::Mon)),
        Setting::After { .. } => false,
    };
    // `formatShortTimestamp(…, formattingLocale)` and `toLocaleDateString(formattingLocale, …)`.
    let time = intl::short_timestamp_in(wake.naive_local(), format, crate::i18n::formatting_override());
    let detail = if names_day || wake.date_naive() == now.date_naive() {
        time
    } else {
        let weekday = intl::weekday(wake.weekday(), false, crate::i18n::formatting_locale());
        format!("{weekday} {time}")
    };
    Some(Preset {
        label,
        detail,
        until: iso(wake),
        after_minutes,
    })
}

/// `resolveSnoozePresets`: soonest first, one row per wake minute, then "Indefinitely".
pub fn presets_from(settings: &[Setting], now: DateTime<Local>, format: TimestampFormat) -> Vec<Preset> {
    let minute = |preset: &Preset| {
        DateTime::parse_from_rfc3339(&preset.until)
            .map(|at| at.timestamp() / 60)
            .unwrap_or_default()
    };
    let mut presets: Vec<Preset> = settings
        .iter()
        .filter_map(|setting| resolve(*setting, now, format))
        .collect();
    presets.sort_by_key(minute);
    let mut seen = std::collections::HashSet::new();
    presets.retain(|preset| seen.insert(minute(preset)));
    presets.push(Preset {
        label: t_ctx("Indefinitely", "snooze until woken by hand"),

        detail: String::new(),
        until: INDEFINITE.into(),
        after_minutes: None,
    });
    presets
}

/// The menu for the server's `snoozePresets` setting.
pub fn presets_for(settings: &serde_json::Value, now: DateTime<Local>, format: TimestampFormat) -> Vec<Preset> {
    presets_from(&settings_from(settings.get("snoozePresets")), now, format)
}

fn iso(wake: DateTime<Local>) -> String {
    iso_utc(wake.with_timezone(&Utc))
}

fn iso_utc(wake: DateTime<Utc>) -> String {
    wake.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The default menu.
#[cfg(test)]
pub fn presets(now: DateTime<Local>) -> Vec<Preset> {
    presets_from(&default_settings(), now, TimestampFormat::Locale)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Minutes,
    Hours,
    Days,
}

impl Unit {
    pub const ALL: [Unit; 3] = [Unit::Minutes, Unit::Hours, Unit::Days];

    pub fn label(self) -> &'static str {
        match self {
            Unit::Minutes => "Minutes",
            Unit::Hours => "Hours",
            Unit::Days => "Days",
        }
    }

    fn millis(self) -> f64 {
        match self {
            Unit::Minutes => 60_000.,
            Unit::Hours => 3_600_000.,
            Unit::Days => 86_400_000.,
        }
    }
}

/// `CustomSnoozeInput`: a local date and time, or a duration from now.
pub enum CustomSnooze<'a> {
    At { date: NaiveDate, time: NaiveTime },
    After { amount: &'a str, unit: Unit },
}

/// `resolveCustomSnooze`: the wake time, or `None` unless it is valid and in the future.
pub fn resolve_custom(input: &CustomSnooze, now: DateTime<Local>) -> Option<String> {
    let wake = match input {
        CustomSnooze::After { amount, unit } => {
            let amount: f64 = amount.trim().parse().ok()?;
            if !amount.is_finite() || amount <= 0. {
                return None;
            }
            now + Duration::milliseconds((amount * unit.millis()) as i64)
        }
        // A time skipped by a DST change does not exist; a repeated one takes its first.
        CustomSnooze::At { date, time } => Local
            .from_local_datetime(&date.and_time(*time))
            .earliest()?,
    };
    (wake > now).then(|| iso(wake))
}

/// The weeks DayPicker shows for a month, from `week_start`, with the outside days that fill them.
pub fn calendar_weeks(month: NaiveDate, week_start: Weekday) -> Vec<[NaiveDate; 7]> {
    let first = month.with_day(1).unwrap_or(month);
    let lead = (first.weekday().num_days_from_sunday() + 7 - week_start.num_days_from_sunday()) % 7;
    let mut day = first - Duration::days(lead as i64);
    let mut weeks = Vec::new();
    while weeks.is_empty() || day.month() == first.month() {
        let week: [NaiveDate; 7] = std::array::from_fn(|i| day + Duration::days(i as i64));
        day += Duration::days(7);
        weeks.push(week);
    }
    weeks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_follow_the_web_defaults() {
        // A Wednesday at 10:00 local.
        let now = Local.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap();
        let labels: Vec<String> = presets(now).into_iter().map(|p| p.label).collect();
        assert_eq!(
            labels,
            [
                "In 1 hour",
                "In 3 hours",
                "This evening",
                "Tomorrow",
                "Next week",
                "Indefinitely"
            ]
        );
    }

    #[test]
    fn configured_presets_follow_the_web_labels() {
        // A Wednesday at 10:00 local.
        let now = Local.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap();
        let settings = settings_from(Some(&serde_json::json!([
            {"kind": "after", "minutes": 90},
            {"kind": "after", "minutes": 2880},
            {"kind": "at", "day": "saturday", "time": "09:00"},
            {"kind": "at", "day": "wednesday", "time": "08:00"},
            {"kind": "at", "day": "today", "time": "09:00"},
        ])));
        assert_eq!(settings.len(), 5);
        let shown: Vec<(String, String)> = presets_from(&settings, now, TimestampFormat::Locale)
            .into_iter()
            .map(|p| (p.label, p.detail))
            .collect();
        assert_eq!(
            shown,
            [
                ("In 90 minutes".into(), "11:30 AM".into()),
                ("In 2 days".into(), "Fri 10:00 AM".into()),
                ("Saturday".into(), "9:00 AM".into()),
                ("Next Wednesday".into(), "8:00 AM".into()),
                ("Indefinitely".into(), String::new()),
            ]
        );
        // The wake time keeps the host's clock; weekday and words follow a language picked by hand.
        let details = |format| -> Vec<String> {
            presets_from(&settings[..2], now, format).into_iter().map(|p| p.detail).collect()
        };
        crate::i18n::intl::tests::host("de-DE");
        assert_eq!(details(TimestampFormat::Locale), ["11:30", "Fri 10:00", ""]);
        let mut prefs = crate::prefs::Prefs::default();
        prefs.client.insert("language".into(), serde_json::json!("de"));
        crate::i18n::apply(&prefs);
        assert_eq!(details(TimestampFormat::Twelve), ["11:30 AM", "Fr 10:00 AM", ""]);
        crate::i18n::intl::tests::host("en-US");
        assert_eq!(details(TimestampFormat::Locale), ["11:30 AM", "Fr 10:00 AM", ""]);
        prefs.client.insert("language".into(), serde_json::json!("en"));
        crate::i18n::apply(&prefs);
        // A malformed list falls back to the defaults.
        let bad = serde_json::json!([{"kind": "after", "minutes": 0}]);
        assert_eq!(settings_from(Some(&bad)), default_settings());
        assert_eq!(Setting::After { minutes: 60 }.id(), "after:60");
    }

    #[test]
    fn evening_drops_after_six() {
        let now = Local.with_ymd_and_hms(2026, 12, 2, 19, 0, 0).unwrap();
        let labels: Vec<String> = presets(now).into_iter().map(|p| p.label).collect();
        assert!(!labels.contains(&"This evening".to_owned()));
    }

    #[test]
    fn after_presets_count_from_the_pick() {
        let now = Local.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap();
        let shown = presets(now);
        let later = (now + Duration::minutes(30)).with_timezone(&Utc);
        assert_eq!(
            shown[0].until_at_pick(later).as_deref(),
            Some(iso(now + Duration::minutes(90)).as_str())
        );
        let evening = shown.iter().find(|p| p.label == "This evening").unwrap();
        let too_late = Local.with_ymd_and_hms(2026, 12, 2, 18, 30, 0).unwrap();
        assert_eq!(evening.until_at_pick(too_late.with_timezone(&Utc)), None);
        let indefinite = shown.last().unwrap();
        assert_eq!(
            indefinite.until_at_pick(later).as_deref(),
            Some(INDEFINITE)
        );
    }

    #[test]
    fn custom_snooze_rejects_the_past_and_bad_input() {
        let now = Local.with_ymd_and_hms(2026, 12, 2, 10, 0, 0).unwrap();
        let today = now.date_naive();
        let at = |hour, minute| CustomSnooze::At {
            date: today,
            time: NaiveTime::from_hms_opt(hour, minute, 0).unwrap(),
        };
        assert_eq!(
            resolve_custom(&at(10, 30), now),
            Some(iso(now + Duration::minutes(30)))
        );
        assert_eq!(resolve_custom(&at(9, 59), now), None);
        let tomorrow = CustomSnooze::At {
            date: today.succ_opt().unwrap(),
            time: NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
        };
        assert!(resolve_custom(&tomorrow, now).is_some());
        let after = |amount| CustomSnooze::After {
            amount,
            unit: Unit::Hours,
        };
        assert_eq!(
            resolve_custom(&after("1.5"), now),
            Some(iso(now + Duration::minutes(90)))
        );
        assert_eq!(resolve_custom(&after("0"), now), None);
        assert_eq!(resolve_custom(&after(""), now), None);
        assert_eq!(resolve_custom(&after("-2"), now), None);
    }

    #[test]
    fn calendar_fills_whole_weeks() {
        let november = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let weeks = calendar_weeks(november, Weekday::Sun);
        assert_eq!(weeks.len(), 5);
        assert_eq!(weeks[0][0], NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        assert_eq!(weeks[4][6], NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
        let august = NaiveDate::from_ymd_opt(2026, 8, 1).unwrap();
        assert_eq!(calendar_weeks(august, Weekday::Sun).len(), 6);
        let monday_first = calendar_weeks(november, Weekday::Mon);
        assert_eq!(monday_first.len(), 6);
        assert_eq!(monday_first[0][0], NaiveDate::from_ymd_opt(2026, 10, 26).unwrap());
        assert_eq!(monday_first[5][6], NaiveDate::from_ymd_opt(2026, 12, 6).unwrap());
    }
}
