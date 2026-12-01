//! Reference strings from Node 26.13.1 (ICU 78.3, CLDR 48): `Intl.DateTimeFormat`,
//! `toLocaleString`, `Intl.DisplayNames`, `Intl.ListFormat` and `Intl.Locale#getWeekInfo`.

use super::*;
use chrono::NaiveDateTime;

thread_local! {
    pub(super) static SYSTEM: std::cell::Cell<Option<&'static System>> = const { std::cell::Cell::new(None) };
}

/// Formats as if the host reported `tag`; each test thread keeps its own.
pub(crate) fn host(tag: &str) {
    let system: &'static System = Box::leak(Box::new(System::of(tag.into())));
    SYSTEM.with(|s| s.set(Some(system)));
}

fn at(iso: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(iso, "%Y-%m-%dT%H:%M:%S").unwrap_or_default()
}

const FORMATS: [TimestampFormat; 3] = [TimestampFormat::Locale, TimestampFormat::Twelve, TimestampFormat::TwentyFour];

/// Per host locale and time: `{ hour, minute }`, `toLocaleString` and `{ dateStyle: "medium",
/// timeStyle: "short" }`, each with `hour12` unset, `true` and `false`.
const TIMED: [(&str, &str, &str); 74] = [
    ("en-US", "2026-03-05T21:07:08", "9:07 PM|9:07 PM|21:07|3/5/2026, 9:07:08 PM|3/5/2026, 9:07:08 PM|3/5/2026, 21:07:08|Mar 5, 2026, 9:07 PM|Mar 5, 2026, 9:07 PM|Mar 5, 2026, 21:07"),
    ("en-US", "2026-12-01T00:05:09", "12:05 AM|12:05 AM|00:05|12/1/2026, 12:05:09 AM|12/1/2026, 12:05:09 AM|12/1/2026, 00:05:09|Dec 1, 2026, 12:05 AM|Dec 1, 2026, 12:05 AM|Dec 1, 2026, 00:05"),
    ("en-GB", "2026-03-05T21:07:08", "21:07|9:07 pm|21:07|05/03/2026, 21:07:08|05/03/2026, 9:07:08 pm|05/03/2026, 21:07:08|5 Mar 2026, 21:07|5 Mar 2026, 09:07 pm|5 Mar 2026, 21:07"),
    ("en-GB", "2026-12-01T00:05:09", "0:05|12:05 am|0:05|01/12/2026, 00:05:09|01/12/2026, 12:05:09 am|01/12/2026, 00:05:09|1 Dec 2026, 00:05|1 Dec 2026, 12:05 am|1 Dec 2026, 00:05"),
    ("en-AU", "2026-03-05T21:07:08", "9:07 pm|9:07 pm|21:07|05/03/2026, 9:07:08 pm|05/03/2026, 9:07:08 pm|05/03/2026, 21:07:08|5 Mar 2026, 9:07 pm|5 Mar 2026, 9:07 pm|5 Mar 2026, 21:07"),
    ("en-AU", "2026-12-01T00:05:09", "12:05 am|12:05 am|00:05|01/12/2026, 12:05:09 am|01/12/2026, 12:05:09 am|01/12/2026, 00:05:09|1 Dec 2026, 12:05 am|1 Dec 2026, 12:05 am|1 Dec 2026, 00:05"),
    ("en-CA", "2026-03-05T21:07:08", "9:07 p.m.|9:07 p.m.|21:07|2026-03-05, 9:07:08 p.m.|2026-03-05, 9:07:08 p.m.|2026-03-05, 21:07:08|Mar 5, 2026, 9:07 p.m.|Mar 5, 2026, 9:07 p.m.|Mar 5, 2026, 21:07"),
    ("en-CA", "2026-12-01T00:05:09", "12:05 a.m.|12:05 a.m.|00:05|2026-12-01, 12:05:09 a.m.|2026-12-01, 12:05:09 a.m.|2026-12-01, 00:05:09|Dec 1, 2026, 12:05 a.m.|Dec 1, 2026, 12:05 a.m.|Dec 1, 2026, 00:05"),
    ("en-IN", "2026-03-05T21:07:08", "9:07 pm|9:07 pm|21:07|5/3/2026, 9:07:08 pm|5/3/2026, 9:07:08 pm|5/3/2026, 21:07:08|5 Mar 2026, 9:07 pm|5 Mar 2026, 9:07 pm|5 Mar 2026, 21:07"),
    ("en-IN", "2026-12-01T00:05:09", "12:05 am|12:05 am|00:05|1/12/2026, 12:05:09 am|1/12/2026, 12:05:09 am|1/12/2026, 00:05:09|1 Dec 2026, 12:05 am|1 Dec 2026, 12:05 am|1 Dec 2026, 00:05"),
    ("de-DE", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|5.3.2026, 21:07:08|5.3.2026, 9:07:08 PM|5.3.2026, 21:07:08|05.03.2026, 21:07|05.03.2026, 09:07 PM|05.03.2026, 21:07"),
    ("de-DE", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|1.12.2026, 00:05:09|1.12.2026, 12:05:09 AM|1.12.2026, 00:05:09|01.12.2026, 00:05|01.12.2026, 12:05 AM|01.12.2026, 00:05"),
    ("de-AT", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|5.3.2026, 21:07:08|5.3.2026, 9:07:08 PM|5.3.2026, 21:07:08|05.03.2026, 21:07|05.03.2026, 09:07 PM|05.03.2026, 21:07"),
    ("de-AT", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|1.12.2026, 00:05:09|1.12.2026, 12:05:09 AM|1.12.2026, 00:05:09|01.12.2026, 00:05|01.12.2026, 12:05 AM|01.12.2026, 00:05"),
    ("de-CH", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|5.3.2026, 21:07:08|5.3.2026, 9:07:08 PM|5.3.2026, 21:07:08|05.03.2026, 21:07|05.03.2026, 09:07 PM|05.03.2026, 21:07"),
    ("de-CH", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|1.12.2026, 00:05:09|1.12.2026, 12:05:09 AM|1.12.2026, 00:05:09|01.12.2026, 00:05|01.12.2026, 12:05 AM|01.12.2026, 00:05"),
    ("es-ES", "2026-03-05T21:07:08", "21:07|9:07 p. m.|21:07|5/3/2026, 21:07:08|5/3/2026, 9:07:08 p. m.|5/3/2026, 21:07:08|5 mar 2026, 21:07|5 mar 2026, 9:07 p. m.|5 mar 2026, 21:07"),
    ("es-ES", "2026-12-01T00:05:09", "0:05|12:05 a. m.|0:05|1/12/2026, 0:05:09|1/12/2026, 12:05:09 a. m.|1/12/2026, 0:05:09|1 dic 2026, 0:05|1 dic 2026, 12:05 a. m.|1 dic 2026, 0:05"),
    ("es-MX", "2026-03-05T21:07:08", "9:07 p.m.|9:07 p.m.|21:07|5/3/2026, 9:07:08 p.m.|5/3/2026, 9:07:08 p.m.|5/3/2026, 21:07:08|5 mar 2026, 9:07 p.m.|5 mar 2026, 9:07 p.m.|5 mar 2026, 21:07"),
    ("es-MX", "2026-12-01T00:05:09", "12:05 a.m.|12:05 a.m.|00:05|1/12/2026, 12:05:09 a.m.|1/12/2026, 12:05:09 a.m.|1/12/2026, 00:05:09|1 dic 2026, 12:05 a.m.|1 dic 2026, 12:05 a.m.|1 dic 2026, 00:05"),
    ("es-419", "2026-03-05T21:07:08", "9:07 p.m.|9:07 p.m.|21:07|5/3/2026, 9:07:08 p.m.|5/3/2026, 9:07:08 p.m.|5/3/2026, 21:07:08|5 mar 2026, 9:07 p.m.|5 mar 2026, 9:07 p.m.|5 mar 2026, 21:07"),
    ("es-419", "2026-12-01T00:05:09", "12:05 a.m.|12:05 a.m.|00:05|1/12/2026, 12:05:09 a.m.|1/12/2026, 12:05:09 a.m.|1/12/2026, 00:05:09|1 dic 2026, 12:05 a.m.|1 dic 2026, 12:05 a.m.|1 dic 2026, 00:05"),
    ("fr-FR", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|05/03/2026 21:07:08|05/03/2026 9:07:08 PM|05/03/2026 21:07:08|5 mars 2026, 21:07|5 mars 2026, 09:07 PM|5 mars 2026, 21:07"),
    ("fr-FR", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|01/12/2026 00:05:09|01/12/2026 12:05:09 AM|01/12/2026 00:05:09|1 déc. 2026, 00:05|1 déc. 2026, 12:05 AM|1 déc. 2026, 00:05"),
    ("fr-CA", "2026-03-05T21:07:08", "21 h 07|9 h 07 p.m.|21 h 07|2026-03-05 21 h 07 min 08 s|2026-03-05 9 h 07 min 08 s p.m.|2026-03-05 21 h 07 min 08 s|5 mars 2026, 21 h 07|5 mars 2026, 09 h 07 p.m.|5 mars 2026, 21 h 07"),
    ("fr-CA", "2026-12-01T00:05:09", "0 h 05|12 h 05 a.m.|0 h 05|2026-12-01 00 h 05 min 09 s|2026-12-01 12 h 05 min 09 s a.m.|2026-12-01 00 h 05 min 09 s|1 déc. 2026, 00 h 05|1 déc. 2026, 12 h 05 a.m.|1 déc. 2026, 00 h 05"),
    ("fr-CH", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|05.03.2026 21:07:08|05.03.2026 9:07:08 PM|05.03.2026 21:07:08|5 mars 2026, 21:07|5 mars 2026, 09:07 PM|5 mars 2026, 21:07"),
    ("fr-CH", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|01.12.2026 00:05:09|01.12.2026 12:05:09 AM|01.12.2026 00:05:09|1 déc. 2026, 00:05|1 déc. 2026, 12:05 AM|1 déc. 2026, 00:05"),
    ("pt-BR", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|05/03/2026, 21:07:08|05/03/2026, 9:07:08 PM|05/03/2026, 21:07:08|5 de mar. de 2026, 21:07|5 de mar. de 2026, 09:07 PM|5 de mar. de 2026, 21:07"),
    ("pt-BR", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|01/12/2026, 00:05:09|01/12/2026, 12:05:09 AM|01/12/2026, 00:05:09|1 de dez. de 2026, 00:05|1 de dez. de 2026, 12:05 AM|1 de dez. de 2026, 00:05"),
    ("pt-PT", "2026-03-05T21:07:08", "21:07|9:07 p.m.|21:07|05/03/2026, 21:07:08|05/03/2026, 9:07:08 p.m.|05/03/2026, 21:07:08|05/03/2026, 21:07|05/03/2026, 09:07 p.m.|05/03/2026, 21:07"),
    ("pt-PT", "2026-12-01T00:05:09", "0:05|12:05 a.m.|0:05|01/12/2026, 00:05:09|01/12/2026, 12:05:09 a.m.|01/12/2026, 00:05:09|01/12/2026, 00:05|01/12/2026, 12:05 a.m.|01/12/2026, 00:05"),
    ("zh-CN", "2026-03-05T21:07:08", "21:07|下午9:07|21:07|2026/3/5 21:07:08|2026/3/5 下午9:07:08|2026/3/5 21:07:08|2026年3月5日 21:07|2026/3/5 下午09:07|2026年3月5日 21:07"),
    ("zh-CN", "2026-12-01T00:05:09", "0:05|上午12:05|0:05|2026/12/1 00:05:09|2026/12/1 上午12:05:09|2026/12/1 00:05:09|2026年12月1日 00:05|2026/12/1 上午12:05|2026年12月1日 00:05"),
    ("zh-TW", "2026-03-05T21:07:08", "下午9:07|下午9:07|21:07|2026/3/5\u{2009}下午9:07:08|2026/3/5\u{2009}下午9:07:08|2026/3/5\u{2009}21:07:08|2026年3月5日 晚上9:07|2026年3月5日 晚上9:07|2026/3/5\u{2009}21:07"),
    ("zh-TW", "2026-12-01T00:05:09", "上午12:05|上午12:05|00:05|2026/12/1\u{2009}上午12:05:09|2026/12/1\u{2009}上午12:05:09|2026/12/1\u{2009}00:05:09|2026年12月1日 凌晨12:05|2026年12月1日 凌晨12:05|2026/12/1\u{2009}00:05"),
    ("zh-HK", "2026-03-05T21:07:08", "下午9:07|下午9:07|21:07|5/3/2026\u{2009}下午9:07:08|5/3/2026\u{2009}下午9:07:08|5/3/2026\u{2009}21:07:08|2026年3月5日 下午9:07|2026年3月5日 下午9:07|5/3/2026\u{2009}21:07"),
    ("zh-HK", "2026-12-01T00:05:09", "上午12:05|上午12:05|00:05|1/12/2026\u{2009}上午12:05:09|1/12/2026\u{2009}上午12:05:09|1/12/2026\u{2009}00:05:09|2026年12月1日 上午12:05|2026年12月1日 上午12:05|1/12/2026\u{2009}00:05"),
    ("ja-JP", "2026-03-05T21:07:08", "21:07|午後9:07|21:07|2026/3/5 21:07:08|2026/3/5 午後9:07:08|2026/3/5 21:07:08|2026/03/05 21:07|2026/03/05 午後9:07|2026/03/05 21:07"),
    ("ja-JP", "2026-12-01T00:05:09", "0:05|午前0:05|0:05|2026/12/1 0:05:09|2026/12/1 午前0:05:09|2026/12/1 0:05:09|2026/12/01 0:05|2026/12/01 午前0:05|2026/12/01 0:05"),
    ("ko-KR", "2026-03-05T21:07:08", "오후 9:07|오후 9:07|21:07|2026. 3. 5. 오후 9:07:08|2026. 3. 5. 오후 9:07:08|2026. 3. 5. 21시 7분 8초|2026. 3. 5. 오후 9:07|2026. 3. 5. 오후 9:07|2026. 3. 5. 21:07"),
    ("ko-KR", "2026-12-01T00:05:09", "오전 12:05|오전 12:05|00:05|2026. 12. 1. 오전 12:05:09|2026. 12. 1. 오전 12:05:09|2026. 12. 1. 0시 5분 9초|2026. 12. 1. 오전 12:05|2026. 12. 1. 오전 12:05|2026. 12. 1. 00:05"),
    ("ru-RU", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|05.03.2026, 21:07:08|05.03.2026, 9:07:08 PM|05.03.2026, 21:07:08|5 мар. 2026 г., 21:07|5 мар. 2026 г., 09:07 PM|5 мар. 2026 г., 21:07"),
    ("ru-RU", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|01.12.2026, 00:05:09|01.12.2026, 12:05:09 AM|01.12.2026, 00:05:09|1 дек. 2026 г., 00:05|1 дек. 2026 г., 12:05 AM|1 дек. 2026 г., 00:05"),
    ("pl-PL", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|5.03.2026, 21:07:08|5.03.2026, 9:07:08 PM|5.03.2026, 21:07:08|5 mar 2026, 21:07|5 mar 2026, 09:07 PM|5 mar 2026, 21:07"),
    ("pl-PL", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|1.12.2026, 00:05:09|1.12.2026, 12:05:09 AM|1.12.2026, 00:05:09|1 gru 2026, 00:05|1 gru 2026, 12:05 AM|1 gru 2026, 00:05"),
    ("sv-SE", "2026-03-05T21:07:08", "21:07|9:07 em|21:07|2026-03-05 21:07:08|2026-03-05 9:07:08 em|2026-03-05 21:07:08|5 mars 2026 21:07|5 mars 2026 09:07 em|5 mars 2026 21:07"),
    ("sv-SE", "2026-12-01T00:05:09", "0:05|12:05 fm|0:05|2026-12-01 00:05:09|2026-12-01 12:05:09 fm|2026-12-01 00:05:09|1 dec. 2026 00:05|1 dec. 2026 12:05 fm|1 dec. 2026 00:05"),
    ("nl-NL", "2026-03-05T21:07:08", "21:07|9:07 p.m.|21:07|5-3-2026, 21:07:08|5-3-2026, 9:07:08 p.m.|5-3-2026, 21:07:08|5 mrt 2026, 21:07|5 mrt 2026, 09:07 p.m.|5 mrt 2026, 21:07"),
    ("nl-NL", "2026-12-01T00:05:09", "0:05|12:05 a.m.|0:05|1-12-2026, 00:05:09|1-12-2026, 12:05:09 a.m.|1-12-2026, 00:05:09|1 dec 2026, 00:05|1 dec 2026, 12:05 a.m.|1 dec 2026, 00:05"),
    ("it-IT", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|05/03/2026, 21:07:08|05/03/2026, 9:07:08 PM|05/03/2026, 21:07:08|5 mar 2026, 21:07|5 mar 2026, 09:07 PM|5 mar 2026, 21:07"),
    ("it-IT", "2026-12-01T00:05:09", "0:05|12:05 AM|0:05|01/12/2026, 00:05:09|01/12/2026, 12:05:09 AM|01/12/2026, 00:05:09|1 dic 2026, 00:05|1 dic 2026, 12:05 AM|1 dic 2026, 00:05"),
    ("da-DK", "2026-03-05T21:07:08", "21.07|9.07 PM|21.07|5.3.2026, 21.07.08|5.3.2026, 9.07.08 PM|5.3.2026, 21.07.08|5. mar. 2026, 21.07|5. mar. 2026, 09.07 PM|5. mar. 2026, 21.07"),
    ("da-DK", "2026-12-01T00:05:09", "0.05|12.05 AM|0.05|1.12.2026, 00.05.09|1.12.2026, 12.05.09 AM|1.12.2026, 00.05.09|1. dec. 2026, 00.05|1. dec. 2026, 12.05 AM|1. dec. 2026, 00.05"),
    ("nb-NO", "2026-03-05T21:07:08", "21:07|9:07 p.m.|21:07|5.3.2026, 21:07:08|5.3.2026, 9:07:08 p.m.|5.3.2026, 21:07:08|5. mars 2026, 21:07|5. mars 2026, 09:07 p.m.|5. mars 2026, 21:07"),
    ("nb-NO", "2026-12-01T00:05:09", "0:05|12:05 a.m.|0:05|1.12.2026, 00:05:09|1.12.2026, 12:05:09 a.m.|1.12.2026, 00:05:09|1. des. 2026, 00:05|1. des. 2026, 12:05 a.m.|1. des. 2026, 00:05"),
    ("fi-FI", "2026-03-05T21:07:08", "21.07|9.07 ip.|21.07|5.3.2026 klo 21.07.08|5.3.2026 klo 9.07.08 ip.|5.3.2026 klo 21.07.08|5.3.2026 klo 21.07|5.3.2026 klo 9.07 ip.|5.3.2026 klo 21.07"),
    ("fi-FI", "2026-12-01T00:05:09", "0.05|12.05 ap.|0.05|1.12.2026 klo 0.05.09|1.12.2026 klo 12.05.09 ap.|1.12.2026 klo 0.05.09|1.12.2026 klo 0.05|1.12.2026 klo 12.05 ap.|1.12.2026 klo 0.05"),
    ("cs-CZ", "2026-03-05T21:07:08", "21:07|9:07 odp.|21:07|5. 3. 2026 21:07:08|5. 3. 2026 9:07:08 odp.|5. 3. 2026 21:07:08|5. 3. 2026 21:07|5. 3. 2026 9:07 odp.|5. 3. 2026 21:07"),
    ("cs-CZ", "2026-12-01T00:05:09", "0:05|12:05 dop.|0:05|1. 12. 2026 0:05:09|1. 12. 2026 12:05:09 dop.|1. 12. 2026 0:05:09|1. 12. 2026 0:05|1. 12. 2026 12:05 dop.|1. 12. 2026 0:05"),
    ("tr-TR", "2026-03-05T21:07:08", "21:07|ÖS 9:07|21:07|05.03.2026 21:07:08|05.03.2026 ÖS 9:07:08|05.03.2026 21:07:08|5 Mar 2026 21:07|5 Mar 2026 ÖS 09:07|5 Mar 2026 21:07"),
    ("tr-TR", "2026-12-01T00:05:09", "0:05|ÖÖ 12:05|0:05|01.12.2026 00:05:09|01.12.2026 ÖÖ 12:05:09|01.12.2026 00:05:09|1 Ara 2026 00:05|1 Ara 2026 ÖÖ 12:05|1 Ara 2026 00:05"),
    ("uk-UA", "2026-03-05T21:07:08", "21:07|9:07 пп|21:07|05.03.2026, 21:07:08|05.03.2026, 9:07:08 пп|05.03.2026, 21:07:08|5 бер. 2026 р., 21:07|5 бер. 2026 р., 09:07 пп|5 бер. 2026 р., 21:07"),
    ("uk-UA", "2026-12-01T00:05:09", "0:05|12:05 дп|0:05|01.12.2026, 00:05:09|01.12.2026, 12:05:09 дп|01.12.2026, 00:05:09|1 груд. 2026 р., 00:05|1 груд. 2026 р., 12:05 дп|1 груд. 2026 р., 00:05"),
    ("en-NL", "2026-03-05T21:07:08", "21:07|9:07 pm|21:07|05/03/2026, 21:07:08|05/03/2026, 9:07:08 pm|05/03/2026, 21:07:08|5 Mar 2026, 21:07|5 Mar 2026, 09:07 pm|5 Mar 2026, 21:07"),
    ("en-NL", "2026-12-01T00:05:09", "0:05|12:05 am|0:05|01/12/2026, 00:05:09|01/12/2026, 12:05:09 am|01/12/2026, 00:05:09|1 Dec 2026, 00:05|1 Dec 2026, 12:05 am|1 Dec 2026, 00:05"),
    ("en-US-u-hc-h23", "2026-03-05T21:07:08", "21:07|9:07 PM|21:07|3/5/2026, 21:07:08|3/5/2026, 9:07:08 PM|3/5/2026, 21:07:08|Mar 5, 2026, 21:07|Mar 5, 2026, 09:07 PM|Mar 5, 2026, 21:07"),
    ("en-US-u-hc-h23", "2026-12-01T00:05:09", "00:05|12:05 AM|00:05|12/1/2026, 00:05:09|12/1/2026, 12:05:09 AM|12/1/2026, 00:05:09|Dec 1, 2026, 00:05|Dec 1, 2026, 12:05 AM|Dec 1, 2026, 00:05"),
    ("en-GB-u-hc-h12", "2026-03-05T21:07:08", "9:07 pm|9:07 pm|21:07|05/03/2026, 9:07:08 pm|05/03/2026, 9:07:08 pm|05/03/2026, 21:07:08|5 Mar 2026, 9:07 pm|5 Mar 2026, 9:07 pm|5 Mar 2026, 21:07"),
    ("en-GB-u-hc-h12", "2026-12-01T00:05:09", "12:05 am|12:05 am|0:05|01/12/2026, 12:05:09 am|01/12/2026, 12:05:09 am|01/12/2026, 00:05:09|1 Dec 2026, 12:05 am|1 Dec 2026, 12:05 am|1 Dec 2026, 0:05"),
    ("zh-TW-u-hc-h23", "2026-03-05T21:07:08", "21:07|下午9:07|21:07|2026/3/5\u{2009}21:07:08|2026/3/5\u{2009}下午9:07:08|2026/3/5\u{2009}21:07:08|2026年3月5日 21:07|2026/3/5\u{2009}下午09:07|2026年3月5日 21:07"),
    ("zh-TW-u-hc-h23", "2026-12-01T00:05:09", "00:05|上午12:05|00:05|2026/12/1\u{2009}00:05:09|2026/12/1\u{2009}上午12:05:09|2026/12/1\u{2009}00:05:09|2026年12月1日 00:05|2026/12/1\u{2009}上午12:05|2026年12月1日 00:05"),
    ("ko-KR-u-hc-h23", "2026-03-05T21:07:08", "21:07|오후 9:07|21:07|2026. 3. 5. 21시 7분 8초|2026. 3. 5. 오후 9:07:08|2026. 3. 5. 21시 7분 8초|2026. 3. 5. 21:07|2026. 3. 5. 오후 09:07|2026. 3. 5. 21:07"),
    ("ko-KR-u-hc-h23", "2026-12-01T00:05:09", "00:05|오전 12:05|00:05|2026. 12. 1. 0시 5분 9초|2026. 12. 1. 오전 12:05:09|2026. 12. 1. 0시 5분 9초|2026. 12. 1. 00:05|2026. 12. 1. 오전 12:05|2026. 12. 1. 00:05"),
];

/// 2026-09-07 15:00, a Monday: numeric, month/day, long, medium, short month/day, month/year,
/// short and long weekday, 12- and 24-hour hour.
const DATED: [(&str, &str); 44] = [
    ("en-US", "9/7/2026|9/7|September 7, 2026|Sep 7, 2026|Sep 7|September 2026|Mon|Monday|3 PM|15:00"),
    ("en-GB", "07/09/2026|07/09|7 September 2026|7 Sept 2026|7 Sept|September 2026|Mon|Monday|3 pm|15:00"),
    ("en-AU", "07/09/2026|7/9|7 September 2026|7 Sept 2026|7 Sept|September 2026|Mon|Monday|3 pm|15:00"),
    ("en-CA", "2026-09-07|09-07|September 7, 2026|Sep 7, 2026|Sep 7|September 2026|Mon|Monday|3 p.m.|15:00"),
    ("en-IN", "7/9/2026|07/09|7 September 2026|7 Sept 2026|7 Sept|September 2026|Mon|Monday|3 pm|15:00"),
    ("de-DE", "7.9.2026|7.9.|7. September 2026|7. Sept. 2026|7. Sept.|September 2026|Mo|Montag|3 PM|15:00 Uhr"),
    ("de-AT", "7.9.2026|7.9.|7. September 2026|7. Sep. 2026|7. Sep.|September 2026|Mo|Montag|3 PM|15:00 Uhr"),
    ("de-CH", "7.9.2026|7.9.|7. September 2026|7. Sept. 2026|7. Sept.|September 2026|Mo|Montag|3 PM|15:00 Uhr"),
    ("es-ES", "7/9/2026|7/9|7 de septiembre de 2026|7 sept 2026|7 sept|septiembre de 2026|lun|lunes|3 p. m.|15:00"),
    ("es-MX", "7/9/2026|7/9|7 de septiembre de 2026|7 sep 2026|7 sep|septiembre de 2026|lun|lunes|3 p.m.|15:00"),
    ("es-419", "7/9/2026|7/9|7 de septiembre de 2026|7 sept 2026|7 sept|septiembre de 2026|lun|lunes|3 p.m.|15:00"),
    ("fr-FR", "07/09/2026|07/09|7 septembre 2026|7 sept. 2026|7 sept.|septembre 2026|lun.|lundi|3 PM|15:00 h"),
    ("fr-CA", "2026-09-07|09-07|7 septembre 2026|7 sept. 2026|7 sept.|septembre 2026|lun.|lundi|3 h p.m.|15:00 h"),
    ("fr-CH", "07.09.2026|07.09.|7 septembre 2026|7 sept. 2026|7 sept.|septembre 2026|lun.|lundi|3 PM|15:00 h"),
    ("pt-BR", "07/09/2026|07/09|7 de setembro de 2026|7 de set. de 2026|7 de set.|setembro de 2026|seg.|segunda-feira|3 PM|15:00"),
    ("pt-PT", "07/09/2026|07/09|7 de setembro de 2026|7/09/2026|7/09|setembro de 2026|segunda|segunda-feira|3 p.m.|15:00"),
    ("zh-CN", "2026/9/7|9/7|2026年9月7日|2026年9月7日|9月7日|2026年9月|周一|星期一|下午3时|15:00时"),
    ("zh-TW", "2026/9/7|9/7|2026年9月7日|2026年9月7日|9月7日|2026年9月|週一|星期一|下午3時|15:00時"),
    ("zh-HK", "7/9/2026|7/9|2026年9月7日|2026年9月7日|9月7日|2026年9月|週一|星期一|下午3時|15:00時"),
    ("ja-JP", "2026/9/7|9/7|2026年9月7日|2026年9月7日|9月7日|2026年9月|月|月曜日|午後3時|15:00時"),
    ("ko-KR", "2026. 9. 7.|9. 7.|2026년 9월 7일|2026년 9월 7일|9월 7일|2026년 9월|월|월요일|오후 3시|15:00시"),
    ("ru-RU", "07.09.2026|07.09|7 сентября 2026 г.|7 сент. 2026 г.|7 сент.|сентябрь 2026 г.|пн|понедельник|3 PM|15:00"),
    ("pl-PL", "7.09.2026|7.09|7 września 2026|7 wrz 2026|7 wrz|wrzesień 2026|pon.|poniedziałek|3 PM|15:00"),
    ("sv-SE", "2026-09-07|7/9|7 september 2026|7 sep. 2026|7 sep.|september 2026|mån|måndag|3 em|15:00"),
    ("nl-NL", "7-9-2026|7-9|7 september 2026|7 sep 2026|7 sep|september 2026|ma|maandag|3 p.m.|15:00"),
    ("it-IT", "07/09/2026|07/09|7 settembre 2026|7 set 2026|7 set|settembre 2026|lun|lunedì|3 PM|15:00"),
    ("da-DK", "7.9.2026|7.9|7. september 2026|7. sep. 2026|7. sep.|september 2026|man.|mandag|3 PM|15:00"),
    ("nb-NO", "7.9.2026|7.9.|7. september 2026|7. sep. 2026|7. sep.|september 2026|man.|mandag|3 p.m.|15:00"),
    ("fi-FI", "7.9.2026|7.9.|7. syyskuuta 2026|7.9.2026|7.9.|syyskuu 2026|ma|maanantai|3 ip.|15:00"),
    ("cs-CZ", "7. 9. 2026|7. 9.|7. září 2026|7. 9. 2026|7. 9.|září 2026|po|pondělí|3 odp.|15:00"),
    ("tr-TR", "07.09.2026|7/9|7 Eylül 2026|7 Eyl 2026|7 Eyl|Eylül 2026|Pzt|Pazartesi|ÖS 3|15:00"),
    ("uk-UA", "07.09.2026|07.09|7 вересня 2026 р.|7 вер. 2026 р.|7 вер.|вересень 2026 р.|пн|понеділок|3 пп|15:00"),
    ("en-NL", "07/09/2026|07/09|7 September 2026|7 Sept 2026|7 Sept|September 2026|Mon|Monday|3 pm|15:00"),
    ("en", "9/7/2026|9/7|September 7, 2026|Sep 7, 2026|Sep 7|September 2026|Mon|Monday|3 PM|15:00"),
    ("de", "7.9.2026|7.9.|7. September 2026|7. Sept. 2026|7. Sept.|September 2026|Mo|Montag|3 PM|15:00 Uhr"),
    ("es", "7/9/2026|7/9|7 de septiembre de 2026|7 sept 2026|7 sept|septiembre de 2026|lun|lunes|3 p. m.|15:00"),
    ("fr", "07/09/2026|07/09|7 septembre 2026|7 sept. 2026|7 sept.|septembre 2026|lun.|lundi|3 PM|15:00 h"),
    ("ja", "2026/9/7|9/7|2026年9月7日|2026年9月7日|9月7日|2026年9月|月|月曜日|午後3時|15:00時"),
    ("ko", "2026. 9. 7.|9. 7.|2026년 9월 7일|2026년 9월 7일|9월 7일|2026년 9월|월|월요일|오후 3시|15:00시"),
    ("pl", "7.09.2026|7.09|7 września 2026|7 wrz 2026|7 wrz|wrzesień 2026|pon.|poniedziałek|3 PM|15:00"),
    ("pt-BR", "07/09/2026|07/09|7 de setembro de 2026|7 de set. de 2026|7 de set.|setembro de 2026|seg.|segunda-feira|3 PM|15:00"),
    ("ru", "07.09.2026|07.09|7 сентября 2026 г.|7 сент. 2026 г.|7 сент.|сентябрь 2026 г.|пн|понедельник|3 PM|15:00"),
    ("sv", "2026-09-07|7/9|7 september 2026|7 sep. 2026|7 sep.|september 2026|mån|måndag|3 em|15:00"),
    ("zh", "2026/9/7|9/7|2026年9月7日|2026年9月7日|9月7日|2026年9月|周一|星期一|下午3时|15:00时"),
];

#[test]
fn timestamps_match_intl_for_the_host_locale() {
    for (tag, iso, expected) in TIMED {
        host(tag);
        let at = at(iso);
        let mut got = Vec::new();
        got.extend(FORMATS.map(|f| short_timestamp(at, f)));
        got.extend(FORMATS.map(|f| full_timestamp(at, f)));
        got.extend(FORMATS.map(|f| date_time_timestamp(at, f)));
        assert_eq!(got.join("|"), expected, "{tag} {iso}");
    }
}

#[test]
fn dates_and_names_match_intl() {
    let at = at("2026-09-07T15:00:00");
    for (tag, expected) in DATED {
        let styles = [
            DateStyle::Numeric,
            DateStyle::NumericMonthDay,
            DateStyle::Long,
            DateStyle::Medium,
            DateStyle::ShortMonthDay,
            DateStyle::MonthYear,
        ];
        let mut got: Vec<String> = styles.iter().map(|style| date(*style, at.date(), tag)).collect();
        got.push(weekday(Weekday::Mon, false, tag).to_owned());
        got.push(weekday(Weekday::Mon, true, tag).to_owned());
        got.push(hour_short(at, true, tag));
        got.push(hour_short(at, false, tag));
        assert_eq!(got.join("|"), expected, "{tag}");
    }
}

#[test]
fn another_locale_keeps_the_host_clock() {
    // `{ hour: "numeric", minute: "2-digit", hourCycle }` in the formatting locale.
    host("en-US");
    let (evening, midnight) = (at("2026-03-05T21:07:08"), at("2026-12-01T00:05:09"));
    let locale = TimestampFormat::Locale;
    assert_eq!(short_timestamp_in(evening, locale, Some("de")), "9:07 PM");
    assert_eq!(short_timestamp_in(midnight, locale, Some("ja")), "午前12:05");
    assert_eq!(short_timestamp_in(evening, locale, Some("ko")), "오후 9:07");
    assert_eq!(short_timestamp_in(evening, TimestampFormat::TwentyFour, Some("de")), "21:07");
    assert_eq!(short_timestamp_in(evening, locale, None), "9:07 PM");
    host("ja-JP");
    assert_eq!(short_timestamp_in(evening, locale, Some("en")), "21:07");
    assert_eq!(short_timestamp_in(midnight, TimestampFormat::Twelve, None), "午前0:05");
    host("de-DE-u-hc-h12");
    assert_eq!(short_timestamp_in(midnight, locale, Some("zh")), "上午12:05");
    assert!(hour12(TimestampFormat::Locale));
    host("en-GB");
    assert!(!hour12(TimestampFormat::Locale));
    assert!(hour12(TimestampFormat::Twelve));
}

#[test]
fn day_aware_and_upcoming_name_the_day() {
    host("de-DE");
    let now = at("2026-03-05T22:00:00");
    let format = TimestampFormat::Locale;
    assert_eq!(day_aware_timestamp(at("2026-03-05T21:07:08"), now, format), "21:07");
    assert_eq!(day_aware_timestamp(at("2026-03-04T21:07:08"), now, format), "yesterday at 21:07");
    assert_eq!(day_aware_timestamp(at("2026-03-01T09:05:00"), now, format), "1.3. 9:05");
    assert_eq!(day_aware_timestamp(at("2025-12-31T09:05:00"), now, format), "31.12.2025 9:05");
    assert_eq!(upcoming_timestamp(at("2026-03-06T08:00:00"), now, format), "tomorrow at 8:00");
    assert_eq!(upcoming_timestamp(at("2026-03-09T08:00:00"), now, format), "9.3. 8:00");
    assert_eq!(upcoming_timestamp(at("2026-03-04T08:00:00"), now, format), "yesterday at 8:00");
    host("en-US");
    assert_eq!(upcoming_timestamp(at("2027-01-02T08:00:00"), now, format), "1/2/2027 8:00 AM");
    assert_eq!(day_aware_timestamp(at("2026-02-11T16:32:00"), now, format), "2/11 4:32 PM");
    crate::i18n::set_locale("de");
    assert_eq!(day_aware_timestamp(at("2026-03-04T21:07:08"), now, format), "gestern um 9:07 PM");
    crate::i18n::set_locale("en");
}

#[test]
fn schedules_write_their_time_of_day() {
    host("en-US");
    assert_eq!(time_of_day("9:30", TimestampFormat::Locale), "9:30 AM");
    assert_eq!(time_of_day("21:05", TimestampFormat::Locale), "9:05 PM");
    assert_eq!(time_of_day("21:05", TimestampFormat::TwentyFour), "21:05");
    assert_eq!(time_of_day("9:5", TimestampFormat::Locale), "9:5");
    host("fr-CA");
    assert_eq!(time_of_day("07:00", TimestampFormat::Locale), "7 h 00");
}

#[test]
fn chat_tooltips_name_the_long_date() {
    host("en-US");
    let at = at("2026-03-05T21:07:08");
    assert_eq!(chat_timestamp_tooltip(at, TimestampFormat::Locale), "9:07 PM, 5th March 2026");
    assert_eq!(chat_timestamp_tooltip(at.with_day(22).unwrap_or(at), TimestampFormat::TwentyFour), "21:07, 22nd March 2026");
    host("de-DE");
    crate::i18n::set_locale("de");
    assert_eq!(chat_timestamp_tooltip(at, TimestampFormat::Locale), "21:07, 5. März 2026");
    crate::i18n::set_locale("ja");
    host("en-GB");
    assert_eq!(chat_timestamp_tooltip(at, TimestampFormat::Locale), "2026年3月5日 21:07");
    crate::i18n::set_locale("en");
}

#[test]
fn weeks_start_where_the_region_starts_them() {
    for (tag, first) in [
        ("en-US", Weekday::Sun),
        ("en-GB", Weekday::Mon),
        ("de", Weekday::Mon),
        ("de-US", Weekday::Sun),
        ("pt-BR", Weekday::Sun),
        ("pt-PT", Weekday::Sun),
        ("ar-EG", Weekday::Sat),
        ("zh-TW", Weekday::Sun),
        ("zh-CN", Weekday::Mon),
        ("fr-CA", Weekday::Sun),
        ("en", Weekday::Sun),
        ("ja", Weekday::Sun),
        ("en-150", Weekday::Mon),
        ("es-419", Weekday::Mon),
        ("en-US-u-hc-h23", Weekday::Sun),
    ] {
        assert_eq!(week_start(tag), first, "{tag}");
    }
}

#[test]
fn system_tags_follow_electron() {
    // `ElectronApp.test.ts`.
    assert_eq!(system_tag("en_GB", None).as_deref(), Some("en-GB"));
    assert_eq!(system_tag("en-US@rg=nlzzzz", Some("h12")).as_deref(), Some("en-NL-u-hc-h12"));
    assert_eq!(system_tag("en_US@rg=nlzzzz", None).as_deref(), Some("en-NL"));
    assert_eq!(system_tag("en-GB", Some("h23")).as_deref(), Some("en-GB-u-hc-h23"));
    assert_eq!(system_tag("de_DE@calendar=buddhist", None).as_deref(), Some("de-DE"));
    assert_eq!(system_tag("zh_Hant_TW", None).as_deref(), Some("zh-Hant-TW"));
    assert_eq!(system_tag("de@rg=atzzzz", None).as_deref(), Some("de-AT"));
    assert!(well_formed("en-US-u-hc-h23"));
    assert!(!well_formed("C"));
    assert_eq!(Locale::of("zh-Hant-TW"), Locale::of("zh-TW"));
    assert_eq!(Locale::of("en-us").entry, "en");
    assert_eq!(Locale::of("nb-NO").entry, "nb");
}

#[test]
fn language_names_match_display_names() {
    let codes = ["de", "en", "yue", "haw", "jw", "tl", "nb", "no", "zh", "fil", "xx"];
    for (tag, expected) in [
        ("en", "German|English|Cantonese|Hawaiian|Javanese|Filipino|Norwegian Bokmål|Norwegian|Chinese|Filipino|xx"),
        ("de", "Deutsch|Englisch|Kantonesisch|Hawaiisch|Javanisch|Filipino|Norwegisch (Bokmål)|Norwegisch|Chinesisch|Filipino|xx"),
        ("ja", "ドイツ語|英語|広東語|ハワイ語|ジャワ語|フィリピノ語|ノルウェー語(ブークモール)|ノルウェー語|中国語|フィリピノ語|xx"),
        ("zh", "德语|英语|粤语|夏威夷语|爪哇语|菲律宾语|书面挪威语|挪威语|中文|菲律宾语|xx"),
        ("pt-BR", "alemão|inglês|cantonês|havaiano|javanês|filipino|bokmål norueguês|norueguês|chinês|filipino|xx"),
    ] {
        let got: Vec<String> = codes.iter().map(|code| language_name(code, tag)).collect();
        assert_eq!(got.join("|"), expected, "{tag}");
    }
}

#[test]
fn lists_match_list_format() {
    let lists: [&[&str]; 5] = [&[], &["A"], &["A", "B"], &["A", "B", "C"], &["A", "B", "C", "D"]];
    for (tag, expected) in [
        ("en", "|A|A and B|A, B, and C|A, B, C, and D"),
        ("de", "|A|A und B|A, B und C|A, B, C und D"),
        ("es", "|A|A y B|A, B y C|A, B, C y D"),
        ("ja", "|A|A、B|A、B、C|A、B、C、D"),
        ("ko", "|A|A 및 B|A, B 및 C|A, B, C 및 D"),
        ("zh", "|A|A和B|A、B和C|A、B、C和D"),
    ] {
        let got: Vec<String> = lists.iter().map(|items| conjunction(items, tag)).collect();
        assert_eq!(got.join("|"), expected, "{tag}");
    }
    let spanish: Vec<String> = ["Inés", "isla", "hielo", "hiato", "hijo", "Hi", "hia", "yo"]
        .iter()
        .map(|word| conjunction(&["a", word], "es"))
        .collect();
    assert_eq!(spanish.join("|"), "a e Inés|a e isla|a y hielo|a y hiato|a e hijo|a e Hi|a y hia|a y yo");
    assert_eq!(conjunction(&["a", "b", "Inés"], "es"), "a, b e Inés");
}
