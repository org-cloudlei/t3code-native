// Writes src/i18n/intl.json from this Node's `Intl`: the patterns, names and week data the
// formatters in src/i18n/intl.rs fill, for the UI languages and the region variants a host
// locale is likely to be, then checks the table reproduces `Intl` for every locale and kind.
// Run after changing a kind or the locale list: `node scripts/sync-intl.mjs`.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const root = NodePath.join(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "..");
const catalog = JSON.parse(
  NodeFS.readFileSync(NodePath.join(root, "../server/src/speech/catalog.json"), "utf8"),
);

const UI_LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pl", "pt-BR", "ru", "sv", "zh"];
const LANGUAGES = [
  "en",
  "de",
  "es",
  "fr",
  "ja",
  "ko",
  "pl",
  "pt",
  "ru",
  "sv",
  "zh",
  "nl",
  "it",
  "da",
  "nb",
  "no",
  "fi",
  "cs",
  "tr",
  "uk",
];
const LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const REGIONS = ["001", "150", "419"];
for (const a of LETTERS) for (const b of LETTERS) REGIONS.push(a + b);

const available = (tag) => {
  try {
    return new Intl.DateTimeFormat(tag).resolvedOptions().locale === tag;
  } catch {
    return false;
  }
};
const tags = [];
for (const language of LANGUAGES) {
  tags.push(language);
  for (const suffix of ["Hans", "Hant", ...REGIONS]) {
    if (available(`${language}-${suffix}`)) tags.push(`${language}-${suffix}`);
  }
}

const UTC = { timeZone: "UTC" };
/** Kinds with a 12- and a 24-hour pattern: their options for `hour12: true` and `false`. */
const TIMED = {
  t: (h12) => ({ hour: "numeric", minute: "2-digit", hour12: h12 }),
  full: (h12) => ({
    year: "numeric",
    month: "numeric",
    day: "numeric",
    hour: "numeric",
    minute: "numeric",
    second: "numeric",
    hour12: h12,
  }),
  dt: (h12) => ({ dateStyle: "medium", timeStyle: "short", hour12: h12 }),
  hour: (h12) => (h12 ? { hour: "numeric", hour12: true } : { hour: "2-digit", hourCycle: "h23" }),
};
/** Kinds the host locale formats, which macOS's 12/24-hour switch tags with `-u-hc-`. */
const SYSTEM = ["t", "full", "dt"];
const EXTENSIONS = ["12", "23"];
/** `hour12` unset, `true`, `false`. */
const HOUR12 = { u: undefined, t: true, f: false };
const DATES = {
  md: { month: "numeric", day: "numeric" },
  ymd: { year: "numeric", month: "numeric", day: "numeric" },
  long: { day: "numeric", month: "long", year: "numeric" },
  med: { month: "short", day: "numeric", year: "numeric" },
  dm: { month: "short", day: "numeric" },
  cap: { month: "long", year: "numeric" },
};
const MONTH_LISTS = {
  MMMM: { day: "numeric", month: "long" },
  MMM: { day: "numeric", month: "short" },
  LLLL: { month: "long" },
  LLL: { month: "short" },
};

const at = (month, day, hour, minute, second = 8) =>
  new Date(Date.UTC(2026, month - 1, day, hour, minute, second));
const valueOf = (format, date, type) =>
  format.formatToParts(date).find((p) => p.type === type)?.value;
const withHour12 = (options, hour12) => {
  const { hour12: _, ...rest } = options;
  return hour12 === undefined ? rest : { ...rest, hour12 };
};
const twelveHour = (cycle) => cycle === "h11" || cycle === "h12";

function pattern(entry, tag, kind, options) {
  const format = new Intl.DateTimeFormat(tag, { ...options, ...UTC });
  const resolved = format.resolvedOptions();
  if (resolved.numberingSystem !== "latn" || resolved.calendar !== "gregory") {
    throw new Error(`${tag}: ${resolved.numberingSystem} ${resolved.calendar}`);
  }
  let out = "";
  for (const { type, value } of format.formatToParts(at(3, 5, 9, 7))) {
    if (type === "literal") {
      if (/[{}]/.test(value)) throw new Error(`${tag} ${kind}: brace in ${value}`);
      out += value;
    } else if (type === "year") {
      if (value !== "2026") throw new Error(`${tag} ${kind}: year ${value}`);
      out += "{y}";
    } else if (type === "month" && /^\d+$/.test(value)) {
      out += value.length === 2 ? "{MM}" : "{M}";
    } else if (type === "month") {
      const list = Array.from({ length: 12 }, (_, i) =>
        valueOf(format, at(i + 1, 5, 9, 7), "month"),
      );
      let key = Object.keys(MONTH_LISTS).find((k) => entry[k].join() === list.join());
      if (!key) entry[(key = `N${kind}`)] = list;
      out += `{${key}}`;
    } else if (type === "day") {
      out += value.length === 2 ? "{dd}" : "{d}";
    } else if (type === "hour") {
      const letter = { h11: "K", h12: "h", h23: "H" }[resolved.hourCycle];
      if (!letter) throw new Error(`${tag} ${kind}: ${resolved.hourCycle}`);
      out += `{${value.length === 2 ? letter + letter : letter}}`;
    } else if (type === "minute") {
      out += value.length === 2 ? "{mm}" : "{m}";
    } else if (type === "second") {
      out += value.length === 2 ? "{ss}" : "{s}";
    } else if (type === "dayPeriod") {
      const periods = Array.from({ length: 24 }, (_, h) =>
        valueOf(format, at(3, 5, h, 7), "dayPeriod"),
      );
      const halves = periods.every((p, h) => p === periods[h < 12 ? 0 : 12]);
      const list = halves ? [periods[0], periods[12]] : periods;
      const key = ["a", "b"].find((k) => !entry[k] || entry[k].join() === list.join());
      if (!key) throw new Error(`${tag} ${kind}: a third day period list`);
      entry[key] = list;
      out += `{${key}}`;
    } else {
      throw new Error(`${tag} ${kind}: part ${type}`);
    }
  }
  return { out, cycle: resolved.hourCycle };
}

function localeData(tag) {
  const entry = {};
  const list = (options, count, date) =>
    Array.from({ length: count }, (_, i) =>
      valueOf(
        new Intl.DateTimeFormat(tag, { ...options, ...UTC }),
        date(i),
        options.weekday ? "weekday" : "month",
      ),
    );
  for (const [key, options] of Object.entries(MONTH_LISTS)) {
    entry[key] = list(options, 12, (i) => at(i + 1, 5, 12, 0));
  }
  // 2024-01-07 was a Sunday.
  const sunday = (i) => new Date(Date.UTC(2024, 0, 7 + i, 12));
  entry.EEE = list({ weekday: "short" }, 7, sunday);
  entry.EEEE = list({ weekday: "long" }, 7, sunday);
  const cycle = new Intl.DateTimeFormat(tag, withHour12(TIMED.t(true))).resolvedOptions().hourCycle;
  entry.hc = twelveHour(cycle) ? 12 : 24;
  for (const [kind, options] of Object.entries(TIMED)) {
    entry[kind] = [true, false].map((h12) => pattern(entry, tag, kind, options(h12)).out);
  }
  for (const kind of SYSTEM) {
    for (const extension of EXTENSIONS) {
      for (const [key, hour12] of Object.entries(HOUR12)) {
        const options = withHour12(TIMED[kind](true), hour12);
        const { out, cycle } = pattern(entry, `${tag}-u-hc-h${extension}`, kind, options);
        const twelve = hour12 ?? extension === "12";
        if (twelveHour(cycle) !== twelve) throw new Error(`${tag} ${kind}: ${cycle} for ${key}`);
        entry[`${kind}~${extension}${key}`] = out === entry[kind][twelve ? 0 : 1] ? "=" : out;
      }
    }
  }
  for (const [kind, options] of Object.entries(DATES)) {
    entry[kind] = pattern(entry, tag, kind, options).out;
  }
  return entry;
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
/** What a key reads when no entry up the chain has it. */
function absent(tag, key) {
  if (key.includes("~")) return "=";
  if (key === "LLLL") return field(tag, "MMMM");
  if (key === "LLL") return field(tag, "MMM");
  return undefined;
}

/** The entry `intl.rs` starts from: exact, then without the script, then the script, then the language. */
function fallback(tag) {
  const [language, ...rest] = tag.split("-u-")[0].split("-");
  const script = rest.find((s) => s.length === 4);
  const region = rest.find((s) => s.length === 2 || s.length === 3);
  const candidates = [
    tag.split("-u-")[0],
    region && `${language}-${region}`,
    script && `${language}-${script}`,
    language,
  ];
  return candidates.find((c) => c && c in locales) ?? "en";
}

function field(tag, key) {
  for (let name = fallback(tag); name;) {
    const entry = locales[name];
    if (key in entry) return entry[key];
    name = entry["^"] ?? (name.includes("-") ? name.split("-")[0] : undefined);
  }
  return absent(tag, key);
}

const full = new Map();
const locales = {};
const size = (value) => JSON.stringify(value).length;
const rank = (tag) => (!tag.includes("-") ? 0 : /-(\d{3}|Hans|Hant)$/.test(tag) ? 1 : 2);
for (const tag of tags.toSorted((a, b) => rank(a) - rank(b) || a.localeCompare(b))) {
  const entry = localeData(tag);
  full.set(tag, entry);
  const language = tag.split("-")[0];
  const parents = [...full.keys()].filter(
    (t) => t !== tag && (tag === language ? !t.includes("-") : t.split("-")[0] === language),
  );
  const changes = (parent) =>
    Object.fromEntries(
      Object.entries(entry).filter(([key, value]) => !same(value, full.get(parent)[key])),
    );
  const best = parents
    .map((parent) => ({ parent, changes: changes(parent) }))
    .toSorted((a, b) => size(a.changes) - size(b.changes))[0];
  if (tag === language && (!best || size(best.changes) > 2)) {
    locales[tag] = {};
  } else {
    const inherited =
      tag === language ? best.parent : best.parent === language ? undefined : best.parent;
    locales[tag] = { ...(inherited ? { "^": inherited } : {}), ...best.changes };
  }
  // Inheritance and the defaults above may resolve a key differently from this locale's own data.
  for (const [key, value] of Object.entries(entry)) {
    if (!same(field(tag, key), value)) locales[tag][key] = value;
  }
  if (tag !== language && Object.keys(locales[tag]).length === 0) delete locales[tag];
}

function timed(tag, kind, extension, hour12) {
  const twelve = hour12 ?? (extension ? extension === "12" : field(tag, "hc") === 12);
  const base = field(tag, kind)[twelve ? 0 : 1];
  if (!extension) return base;
  const variant = field(
    tag,
    `${kind}~${extension}${{ undefined: "u", true: "t", false: "f" }[hour12]}`,
  );
  return variant === "=" ? base : variant;
}

function fill(tag, template, date) {
  const pad = (n) => String(n).padStart(2, "0");
  const h = date.getUTCHours();
  const values = {
    y: date.getUTCFullYear(),
    M: date.getUTCMonth() + 1,
    MM: pad(date.getUTCMonth() + 1),
    d: date.getUTCDate(),
    dd: pad(date.getUTCDate()),
    h: ((h + 11) % 12) + 1,
    hh: pad(((h + 11) % 12) + 1),
    K: h % 12,
    KK: pad(h % 12),
    H: h,
    HH: pad(h),
    m: date.getUTCMinutes(),
    mm: pad(date.getUTCMinutes()),
    s: date.getUTCSeconds(),
    ss: pad(date.getUTCSeconds()),
  };
  return template.replace(/\{(\w+)\}/g, (_, key) => {
    if (key in values) return String(values[key]);
    const list = field(tag, key);
    if (key === "a" || key === "b") return list.length === 24 ? list[h] : list[h < 12 ? 0 : 1];
    return list[date.getUTCMonth()];
  });
}

const samples = [];
for (let month = 1; month <= 12; month++) samples.push(at(month, 5, 9, 7));
for (let hour = 0; hour < 24; hour++) {
  for (const minute of [0, 7, 30]) samples.push(at(11, 22, hour, minute, 0));
}
for (const day of [1, 10, 31]) samples.push(at(12, day, 12, 59, 59));
let failures = 0;
const check = (label, got, want) => {
  if (got !== want && failures++ < 20)
    console.error(`${label}: ${JSON.stringify(got)} != ${JSON.stringify(want)}`);
};
for (const tag of [...tags, "en-QQ", "de-US", "zh-Hant-TW", "zh-Hans-SG", "nb-NO"]) {
  const formats = [];
  for (const [kind, options] of Object.entries(TIMED)) {
    for (const h12 of [true, false])
      formats.push([kind, options(h12), timed(tag, kind, null, h12)]);
    if (SYSTEM.includes(kind)) {
      formats.push([kind, withHour12(options(true)), timed(tag, kind, null, undefined)]);
      for (const extension of EXTENSIONS) {
        for (const hour12 of Object.values(HOUR12)) {
          const template = timed(tag, kind, extension, hour12);
          formats.push([kind, withHour12(options(true), hour12), template, `-u-hc-h${extension}`]);
        }
      }
    }
  }
  for (const [kind, options] of Object.entries(DATES))
    formats.push([kind, options, field(tag, kind)]);
  for (const [kind, options, template, extension = ""] of formats) {
    const format = new Intl.DateTimeFormat(tag + extension, { ...options, ...UTC });
    for (const date of samples) {
      check(`${tag}${extension} ${kind}`, fill(tag, template, date), format.format(date));
    }
  }
}
const sample = at(3, 5, 21, 7);
for (const tag of ["en-US", "de", "ko", "zh-TW", "fr-CA"]) {
  check(
    `${tag} toLocaleString`,
    fill(tag, timed(tag, "full", null), sample),
    sample.toLocaleString(tag, UTC),
  );
  check(
    `${tag} toLocaleDateString`,
    fill(tag, field(tag, "ymd"), sample),
    sample.toLocaleDateString(tag, UTC),
  );
}
if (failures > 0) throw new Error(`${failures} mismatches`);

/** `Intl.ListFormat` conjunction separators: two items, then start, middle and end of longer lists. */
function listParts(locale) {
  const format = new Intl.ListFormat(locale, { type: "conjunction" });
  const between = (count, after) => {
    const text = format.format(["\u0001", "\u0002", "\u0003", "\u0004"].slice(0, count));
    const start = text.indexOf(String.fromCharCode(after)) + 1;
    return text.slice(start, text.indexOf(String.fromCharCode(after + 1)));
  };
  return [between(2, 1), between(3, 1), between(4, 2), between(3, 2)];
}

const codes = new Set();
const collect = (value) => {
  if (Array.isArray(value)) value.forEach(collect);
  else if (value && typeof value === "object") {
    for (const [key, inner] of Object.entries(value)) {
      if (key === "languages" && Array.isArray(inner)) inner.forEach((code) => codes.add(code));
      else collect(inner);
    }
  }
};
collect(catalog);
const languageCodes = [...codes].toSorted();

const firstDays = {};
for (const region of REGIONS) {
  const firstDay = new Intl.Locale(`und-${region}`).getWeekInfo().firstDay;
  if (firstDay !== 1) (firstDays[firstDay] ??= []).push(region);
}

const table = {
  node: process.version,
  locales,
  ui: Object.fromEntries(
    UI_LOCALES.map((locale) => {
      const display = new Intl.DisplayNames([locale], { type: "language" });
      const languages = languageCodes.map((code) => display.of(code) ?? code);
      return [locale, { list: listParts(locale), languages }];
    }),
  ),
  languageCodes,
  likelyRegions: Object.fromEntries(
    LANGUAGES.map((l) => [l, new Intl.Locale(l).maximize().region]),
  ),
  firstDays: Object.fromEntries(
    Object.entries(firstDays).map(([day, list]) => [day, list.join(" ")]),
  ),
};
const out = NodePath.join(root, "src/i18n/intl.json");
NodeFS.writeFileSync(out, `${JSON.stringify(table)}\n`);
console.log(`${out}: ${Object.keys(locales).length} locales, ${NodeFS.statSync(out).size} bytes`);
