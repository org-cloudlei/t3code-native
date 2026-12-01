//! `BinaryViewer`'s archives: a ZIP, JAR, TAR or gzip file's entries as folders and files, with
//! their sizes and dates, and a text or picture entry opened in place. Encrypted ZIP entries
//! (traditional ZipCrypto) ask for the password before anything shows.

use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::i18n::{t, t_with};
use super::{action, failure, loading};
use crate::model::file_preview::{format_size, group_digits};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;

/// `boundedZip`'s limits.
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const ENTRY_MAX_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ENTRIES: usize = 2048;
const MAX_RATIO: u64 = 200;
const TEXT_MAX: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    /// `YYYY-MM-DD` of the entry's wall-clock time.
    pub modified: Option<(u32, u32, u32)>,
    pub directory: bool,
    data: Source,
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    /// A ZIP member: where its local header starts, how it is packed and whether it is encrypted.
    Zip {
        header: usize,
        method: u16,
        compressed: u64,
        encrypted: bool,
        check: u8,
    },
    /// Raw bytes inside the (decompressed) archive.
    Range(usize, usize),
}

#[derive(Debug, PartialEq)]
pub enum OpenError {
    Password { incorrect: bool },
    Message(&'static str),
}

pub struct Archive {
    bytes: Arc<Vec<u8>>,
    pub entries: Vec<Entry>,
    password: Option<Vec<u8>>,
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_le(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn dos_date(date: u16) -> Option<(u32, u32, u32)> {
    let (day, month) = (u32::from(date & 0x1f), u32::from((date >> 5) & 0x0f));
    let year = 1980 + u32::from(date >> 9);
    (day > 0 && (1..=12).contains(&month)).then_some((year, month, day))
}

/// The traditional PKWARE cipher's keys.
struct ZipCrypto([u32; 3]);

fn crc32_byte(crc: u32, byte: u8) -> u32 {
    let mut c = (crc ^ u32::from(byte)) & 0xff;
    for _ in 0..8 {
        c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
    }
    (crc >> 8) ^ c
}

impl ZipCrypto {
    fn new(password: &[u8]) -> Self {
        let mut keys = Self([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        for &byte in password {
            keys.update(byte);
        }
        keys
    }

    fn update(&mut self, byte: u8) {
        self.0[0] = crc32_byte(self.0[0], byte);
        self.0[1] = self.0[1]
            .wrapping_add(self.0[0] & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        self.0[2] = crc32_byte(self.0[2], (self.0[1] >> 24) as u8);
    }

    fn decrypt(&mut self, byte: u8) -> u8 {
        let temp = (self.0[2] | 2) & 0xffff;
        let plain = byte ^ ((temp.wrapping_mul(temp ^ 1) >> 8) as u8);
        self.update(plain);
        plain
    }
}

impl Archive {
    /// Reads the archive's directory, by its magic number or name.
    pub fn open(name: &str, bytes: Vec<u8>, password: Option<&str>) -> Result<Self, OpenError> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(OpenError::Message("Preview limited to files under 50 MB."));
        }
        let lower = name.to_ascii_lowercase();
        let magic = u32_le(&bytes, 0).unwrap_or(0);
        let mut archive = if lower.ends_with(".zip")
            || lower.ends_with(".jar")
            || magic == 0x0403_4b50
            || magic == 0x0605_4b50
        {
            let entries = zip_entries(&bytes)?;
            Self {
                bytes: Arc::new(bytes),
                entries,
                password: password.map(|p| p.as_bytes().to_vec()),
            }
        } else if lower.ends_with(".gz") || lower.ends_with(".tgz") || bytes.first() == Some(&0x1f) {
            let expanded = gunzip(&bytes)?;
            let inner = lower.trim_end_matches(".gz");
            if lower.ends_with(".tgz") || inner.ends_with(".tar") {
                let entries = tar_entries(&expanded)?;
                Self { bytes: Arc::new(expanded), entries, password: None }
            } else {
                let base = name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(name)
                    .trim_end_matches(".gz")
                    .trim_end_matches(".GZ");
                let path = if base.is_empty() { "contents" } else { base }.to_owned();
                let size = expanded.len() as u64;
                Self {
                    entries: vec![Entry {
                        path,
                        size,
                        modified: None,
                        directory: false,
                        data: Source::Range(0, expanded.len()),
                    }],
                    bytes: Arc::new(expanded),
                    password: None,
                }
            }
        } else {
            let entries = tar_entries(&bytes)?;
            Self { bytes: Arc::new(bytes), entries, password: None }
        };
        // The password is checked up front, as `boundedZip` does.
        if let Some(entry) = archive.entries.iter().find(|e| matches!(e.data, Source::Zip { encrypted: true, .. })) {
            let Some(password) = archive.password.clone() else {
                return Err(OpenError::Password { incorrect: false });
            };
            if !archive.check(entry, &password) {
                return Err(OpenError::Password { incorrect: true });
            }
        }
        archive.entries.retain(|e| e.directory || !e.path.is_empty());
        if archive.entries.is_empty() {
            return Err(OpenError::Message("This archive has no readable entries."));
        }
        Ok(archive)
    }

    fn check(&self, entry: &Entry, password: &[u8]) -> bool {
        let Source::Zip { header, check, .. } = entry.data else {
            return true;
        };
        let Some(start) = data_start(&self.bytes, header) else {
            return false;
        };
        let Some(head) = self.bytes.get(start..start + 12) else {
            return false;
        };
        let mut keys = ZipCrypto::new(password);
        let mut last = 0;
        for &byte in head {
            last = keys.decrypt(byte);
        }
        last == check
    }

    /// An entry's bytes, unpacked.
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>, &'static str> {
        if entry.size > ENTRY_MAX_BYTES {
            return Err("Entry previews are limited to 10 MB.");
        }
        match entry.data {
            Source::Range(start, end) => Ok(self.bytes[start..end].to_vec()),
            Source::Zip {
                header,
                method,
                compressed,
                encrypted,
                ..
            } => {
                let start = data_start(&self.bytes, header).ok_or("This archive entry is unavailable.")?;
                let end = start
                    .checked_add(compressed as usize)
                    .filter(|end| *end <= self.bytes.len())
                    .ok_or("An archive entry is too large or damaged.")?;
                let mut data = self.bytes[start..end].to_vec();
                if encrypted {
                    let password = self.password.as_deref().ok_or("This file requires a password.")?;
                    let mut keys = ZipCrypto::new(password);
                    for byte in &mut data {
                        *byte = keys.decrypt(*byte);
                    }
                    data.drain(..12.min(data.len()));
                }
                match method {
                    0 => Ok(data),
                    8 => {
                        let mut out = Vec::new();
                        flate2::read::DeflateDecoder::new(data.as_slice())
                            .take(ENTRY_MAX_BYTES + 1)
                            .read_to_end(&mut out)
                            .map_err(|_| "An archive entry is too large or damaged.")?;
                        Ok(out)
                    }
                    _ => Err("This file uses encryption that the preview cannot open."),
                }
            }
        }
    }
}

fn data_start(bytes: &[u8], header: usize) -> Option<usize> {
    (u32_le(bytes, header)? == 0x0403_4b50).then_some(())?;
    let name = usize::from(u16_le(bytes, header + 26)?);
    let extra = usize::from(u16_le(bytes, header + 28)?);
    Some(header + 30 + name + extra)
}

fn zip_entries(bytes: &[u8]) -> Result<Vec<Entry>, OpenError> {
    let unreadable = OpenError::Message("This is not a readable ZIP archive.");
    let floor = bytes.len().saturating_sub(65_557);
    let eocd = (floor..bytes.len().saturating_sub(21))
        .rev()
        .find(|&at| u32_le(bytes, at) == Some(0x0605_4b50))
        .ok_or(unreadable)?;
    let mut count = u64::from(u16_le(bytes, eocd + 10).unwrap_or(0));
    let mut offset = u64::from(u32_le(bytes, eocd + 16).unwrap_or(0));
    if (count == 0xffff || offset == 0xffff_ffff) && eocd >= 20 && u32_le(bytes, eocd - 20) == Some(0x0706_4b50) {
        let record = u64_le(bytes, eocd - 12).ok_or(OpenError::Message("This ZIP64 directory is too large or damaged."))? as usize;
        if u32_le(bytes, record) != Some(0x0606_4b50) {
            return Err(OpenError::Message("Unsupported ZIP64 directory."));
        }
        count = u64_le(bytes, record + 32).unwrap_or(0);
        offset = u64_le(bytes, record + 48).unwrap_or(0);
    }
    if count as usize > MAX_ENTRIES {
        return Err(OpenError::Message("This archive contains more than 2,048 entries."));
    }
    let mut at = offset as usize;
    let mut entries = Vec::with_capacity(count as usize);
    let mut total = 0u64;
    for _ in 0..count {
        let damaged = OpenError::Message("This ZIP directory is damaged.");
        if u32_le(bytes, at) != Some(0x0201_4b50) {
            return Err(damaged);
        }
        let field = |o: usize| u16_le(bytes, at + o).unwrap_or(0);
        let flags = field(8);
        let method = field(10);
        let time = field(12);
        let date = field(14);
        let crc = u32_le(bytes, at + 16).unwrap_or(0);
        let mut compressed = u64::from(u32_le(bytes, at + 20).unwrap_or(0));
        let mut size = u64::from(u32_le(bytes, at + 24).unwrap_or(0));
        let (name_len, extra_len, comment_len) = (usize::from(field(28)), usize::from(field(30)), usize::from(field(32)));
        let mut header = u64::from(u32_le(bytes, at + 42).unwrap_or(0));
        let name = bytes.get(at + 46..at + 46 + name_len).ok_or(OpenError::Message("This ZIP directory is damaged."))?;
        let name = String::from_utf8_lossy(name).into_owned();
        // ZIP64 sizes and offsets live in the extra field when the fields above overflow.
        let mut extra = at + 46 + name_len;
        let extra_end = extra + extra_len;
        while extra + 4 <= extra_end {
            let (id, len) = (u16_le(bytes, extra).unwrap_or(0), usize::from(u16_le(bytes, extra + 2).unwrap_or(0)));
            if id == 1 {
                let mut cursor = extra + 4;
                for value in [&mut size, &mut compressed, &mut header] {
                    if *value == 0xffff_ffff {
                        *value = u64_le(bytes, cursor).unwrap_or(0);
                        cursor += 8;
                    }
                }
            }
            extra += 4 + len;
        }
        total = total.saturating_add(size);
        if total > MAX_BYTES || (compressed > 0 && size / compressed.max(1) > MAX_RATIO) {
            return Err(OpenError::Message(
                "The expanded archive exceeds the preview size or compression ratio limit.",
            ));
        }
        let encrypted = flags & 1 != 0;
        if encrypted && method == 99 {
            return Err(OpenError::Message("This file uses encryption that the preview cannot open."));
        }
        // ZipCrypto's check byte: the time's high byte when sizes follow the data, else the CRC's.
        let check = if flags & 8 != 0 { (time >> 8) as u8 } else { (crc >> 24) as u8 };
        entries.push(Entry {
            directory: name.ends_with('/'),
            path: name.trim_end_matches('/').to_owned(),
            size,
            modified: dos_date(date),
            data: Source::Zip {
                header: header as usize,
                method,
                compressed,
                encrypted,
                check,
            },
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, OpenError> {
    let limit = MAX_BYTES.min(bytes.len() as u64 * MAX_RATIO);
    let mut out = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes)
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|_| OpenError::Message("Could not read this file."))?;
    if out.len() as u64 > limit {
        return Err(OpenError::Message(
            "The expanded archive exceeds the preview size or compression ratio limit.",
        ));
    }
    Ok(out)
}

/// `tarEntries`: ustar headers, GNU long names and PAX paths.
fn tar_entries(bytes: &[u8]) -> Result<Vec<Entry>, OpenError> {
    let text = |at: usize, len: usize| -> String {
        let raw = bytes.get(at..at + len).unwrap_or_default();
        let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).into_owned()
    };
    let octal = |at: usize, len: usize| -> Result<u64, OpenError> {
        let value = text(at, len);
        let value = value.trim();
        if value.is_empty() {
            return Ok(0);
        }
        u64::from_str_radix(value, 8)
            .map_err(|_| OpenError::Message("This TAR uses an unsupported numeric format."))
    };
    let mut entries = Vec::new();
    let mut offset = 0;
    let mut long_name: Option<String> = None;
    let mut pax_path: Option<String> = None;
    while offset + 512 <= bytes.len() {
        let block = &bytes[offset..offset + 512];
        if block.iter().all(|b| *b == 0) {
            break;
        }
        if entries.len() >= MAX_ENTRIES {
            return Err(OpenError::Message("This archive contains more than 2,048 entries."));
        }
        let sum: u64 = block
            .iter()
            .enumerate()
            .map(|(i, b)| if (148..156).contains(&i) { 32 } else { u64::from(*b) })
            .sum();
        if sum != octal(offset + 148, 8)? {
            return Err(OpenError::Message("The TAR header is damaged."));
        }
        let kind = block[156];
        let size = octal(offset + 124, 12)?;
        let data = offset + 512;
        let end = data
            .checked_add(size as usize)
            .filter(|end| *end <= bytes.len())
            .ok_or(OpenError::Message("An archive entry is too large or damaged."))?;
        match kind {
            b'L' => long_name = Some(text(data, size as usize)),
            b'x' => {
                let records = String::from_utf8_lossy(&bytes[data..end]).into_owned();
                pax_path = records.lines().find_map(|line| {
                    let (_, rest) = line.split_once(' ')?;
                    rest.strip_prefix("path=").map(str::to_owned)
                });
            }
            b'g' | b'K' => {}
            _ => {
                let prefix = text(offset + 345, 155);
                let name = text(offset, 100);
                let path = pax_path
                    .take()
                    .or_else(|| long_name.take())
                    .unwrap_or_else(|| {
                        if prefix.is_empty() {
                            name
                        } else {
                            format!("{prefix}/{name}")
                        }
                    });
                let seconds = octal(offset + 136, 12).unwrap_or(0) as i64;
                let modified = chrono::DateTime::from_timestamp(seconds, 0).map(|at| {
                    use chrono::Datelike;
                    (at.year() as u32, at.month(), at.day())
                });
                let directory = kind == b'5' || path.ends_with('/');
                if matches!(kind, b'0' | b'\0' | b'5' | b'7') {
                    entries.push(Entry {
                        path: path.trim_end_matches('/').trim_start_matches("./").to_owned(),
                        size,
                        modified,
                        directory,
                        data: Source::Range(data, end),
                    });
                }
            }
        }
        offset = data + (size as usize).div_ceil(512) * 512;
    }
    Ok(entries)
}

/// One row of the folder shown: a file, or a folder summing what it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: String,
    pub entry: Option<usize>,
    pub directory: bool,
    pub size: u64,
    pub modified: Option<(u32, u32, u32)>,
}

/// The rows under `folder` (with its trailing slash), folders first.
pub fn rows(entries: &[Entry], folder: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for (index, item) in entries.iter().enumerate() {
        let name = item.path.trim_start_matches('/');
        let Some(rest) = name.strip_prefix(folder) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (path, directory) = match rest.find('/') {
            Some(slash) => (format!("{folder}{}", &rest[..slash]), true),
            None => (name.to_owned(), item.directory),
        };
        if directory && let Some(row) = rows.iter_mut().find(|r| r.directory && r.path == path) {
            row.size += item.size;
            continue;
        }
        rows.push(Row {
            path,
            entry: (!directory).then_some(index),
            directory,
            size: item.size,
            modified: item.modified,
        });
    }
    rows.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
    });
    rows
}

enum Status {
    Loading,
    Password { incorrect: bool },
    Failed(String),
    Ready,
}

/// An opened entry: its text lines, its picture, or why it cannot show.
enum Opened {
    Text(Rc<Vec<String>>),
    Image(Arc<RenderImage>),
    Failed(&'static str),
}

pub struct ArchivePreview {
    name: String,
    bytes: Option<Vec<u8>>,
    archive: Option<Archive>,
    status: Status,
    folder: String,
    opened: Option<(String, Opened)>,
    /// Made with the first prompt, which needs the window.
    password: Option<(Entity<InputState>, Subscription)>,
    scroll: ScrollHandle,
}

impl ArchivePreview {
    pub fn new(name: String, bytes: Vec<u8>) -> Self {
        let mut this = Self {
            name,
            bytes: Some(bytes),
            archive: None,
            status: Status::Loading,
            folder: String::new(),
            opened: None,
            password: None,
            scroll: ScrollHandle::new(),
        };
        this.open(None);
        this
    }

    fn open(&mut self, password: Option<&str>) {
        let Some(bytes) = self.bytes.clone() else { return };
        match Archive::open(&self.name, bytes, password) {
            Ok(archive) => {
                self.archive = Some(archive);
                self.bytes = None;
                self.status = Status::Ready;
            }
            Err(OpenError::Password { incorrect }) => self.status = Status::Password { incorrect },
            Err(OpenError::Message(message)) => self.status = Status::Failed(message.into()),
        }
    }

    fn password_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.password {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.unlock(window, cx);
            }
        });
        self.password = Some((input.clone(), subscription));
        input
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.password else { return };
        let input = input.clone();
        let password = input.read(cx).value().to_string();
        if password.is_empty() {
            return;
        }
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.open(Some(&password));
        cx.notify();
    }

    fn open_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(archive) = &self.archive else { return };
        let entry = archive.entries[index].clone();
        let opened = match archive.read(&entry) {
            Err(message) => Opened::Failed(message),
            Ok(bytes) => match crate::model::file_preview::kind(&entry.path) {
                crate::model::file_preview::Kind::Image => {
                    match crate::ui::media::store::decode(&bytes, 4096) {
                        Some((image, _)) => Opened::Image(image),
                        None => Opened::Failed("Unable to load image."),
                    }
                }
                _ => {
                    let text = bytes.get(..TEXT_MAX).unwrap_or(&bytes);
                    match std::str::from_utf8(text) {
                        Ok(text) if !text.contains('\0') => {
                            Opened::Text(Rc::new(text.lines().map(str::to_owned).collect()))
                        }
                        _ => Opened::Failed("Only UTF-8 text and images can be opened inside an archive."),
                    }
                }
            },
        };
        self.opened = Some((entry.path, opened));
        cx.notify();
    }
}

/// `formatArchiveModifiedDate`: `toLocaleDateString(formattingLocale)` of the entry's wall-clock
/// date.
fn date_label(date: Option<(u32, u32, u32)>) -> String {
    date.and_then(|(y, m, d)| chrono::NaiveDate::from_ymd_opt(y as i32, m, d))
        .map_or_else(|| "-".into(), |date| {
            let tag = crate::i18n::formatting_locale();
            crate::i18n::intl::date(crate::i18n::intl::DateStyle::Numeric, date, tag)
        })
}

impl Render for ArchivePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let border = theme.border.opacity(0.6);
        let password = matches!(self.status, Status::Password { .. })
            .then(|| self.password_input(window, cx));
        let body: AnyElement = match &self.status {
            Status::Loading => loading(cx),
            Status::Failed(message) => failure(message.clone(), None, cx),
            Status::Password { incorrect } => super::password_prompt(
                password.as_ref().expect("made above"),
                *incorrect,
                cx.listener(|this, _: &ClickEvent, window, cx| this.unlock(window, cx)),
                cx,
            ),
            Status::Ready => {
                let archive = self.archive.as_ref().expect("an open archive");
                let total: u64 = archive.entries.iter().map(|e| e.size).sum();
                let can_back = self.opened.is_some() || !self.folder.is_empty();
                let title = self
                    .opened
                    .as_ref()
                    .map(|(path, _)| path.clone())
                    .unwrap_or_else(|| {
                        if self.folder.is_empty() {
                            t("Archive contents")
                        } else {
                            self.folder.clone()
                        }
                    });
                let count = archive.entries.len() as u64;
                let header = h_flex()
                    .h(px(40.))
                    .flex_none()
                    .gap_2()
                    .px_3()
                    .border_b_1()
                    .border_color(border)
                    .tw_xs()
                    .child(
                        action(
                            "archive-back",
                            Lucide::ChevronLeft,
                            if self.opened.is_some() { "Back to archive" } else { "Parent folder" },
                            None,
                            can_back,
                            cx,
                        )
                        .when(can_back, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                if this.opened.take().is_none() {
                                    let trimmed = this.folder.trim_end_matches('/');
                                    this.folder = trimmed
                                        .rfind('/')
                                        .map_or(String::new(), |i| format!("{}/", &trimmed[..i]));
                                }
                                cx.notify();
                            }))
                        }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · {}",
                                t_with(
                                    "{count, plural, one {{formatted} entry} other {{formatted} entries}}",
                                    &[("count", &count.to_string()), ("formatted", &group_digits(count))],
                                ),
                                format_size(total)
                            )),
                    );
                let content: AnyElement = match &self.opened {
                    Some((_, Opened::Failed(message))) => failure(*message, None, cx),
                    Some((_, Opened::Image(image))) => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .child(img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain))
                        .into_any_element(),
                    Some((path, Opened::Text(lines))) => {
                        let dark = theme.is_dark();
                        let lang = crate::ui::right_panel::editor::language(path);
                        let joined = lines.join("\n");
                        let highlights = crate::ui::markdown::syntax::highlight(&lang, &joined, dark);
                        div()
                            .id("archive-text")
                            .size_full()
                            .overflow_y_scroll()
                            .p_3()
                            .font_family(theme.mono_font_family.clone())
                            .tw(13., 20.)
                            .text_color(crate::ui::markdown::syntax::foreground(dark))
                            .child(StyledText::new(joined).with_highlights(highlights.iter().cloned()))
                            .into_any_element()
                    }
                    None => {
                        let rows = rows(&archive.entries, &self.folder);
                        let head = |label: String, right: bool| {
                            div()
                                .px_3()
                                .py_2()
                                .when(right, |d| d.text_right())
                                .child(label)
                        };
                        let table = v_flex()
                            .w_full()
                            .tw_xs()
                            .child(
                                h_flex()
                                    .text_color(theme.muted_foreground)
                                    .child(head(t_jsx_ctx("Name", "column header, file name"), false).flex_1())
                                    .child(head(t_jsx_ctx("Size", "column header, file size"), true).w(px(80.)))
                                    .child(head(t_jsx_ctx("Modified", "column header, last modified date"), true).w(px(112.))),
                            )
                            .children(rows.iter().enumerate().map(|(i, row)| {
                                let hover = theme.muted.opacity(0.4);
                                let primary = theme.primary;
                                let name = row.path[self.folder.len().min(row.path.len())..].to_owned();
                                let (path, entry, directory) = (row.path.clone(), row.entry, row.directory);
                                h_flex()
                                    .id(("archive-row", i))
                                    .border_b_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover))
                                    .child(
                                        h_flex()
                                            .id(("archive-name", i))
                                            .flex_1()
                                            .min_w_0()
                                            .gap_2()
                                            .px_3()
                                            .py_2()
                                            .hover(move |s| s.text_color(primary))
                                            .child(
                                                lucide(if directory { Lucide::Folder } else { Lucide::File })
                                                    .size(px(16.))
                                                    .flex_none()
                                                    .text_color(theme.muted_foreground),
                                            )
                                            .child(div().min_w_0().truncate().child(name)),
                                    )
                                    .child(
                                        div()
                                            .w(px(80.))
                                            .px_3()
                                            .py_2()
                                            .text_right()
                                            .text_color(theme.muted_foreground)
                                            .child(format_size(row.size)),
                                    )
                                    .child(
                                        div()
                                            .w(px(112.))
                                            .px_3()
                                            .py_2()
                                            .text_right()
                                            .text_color(theme.muted_foreground)
                                            .child(date_label(row.modified)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if directory {
                                            this.folder = format!("{path}/");
                                            cx.notify();
                                        } else if let Some(entry) = entry {
                                            this.open_entry(entry, cx);
                                        }
                                    }))
                            }))
                            .when(rows.is_empty(), |d| {
                                d.child(
                                    div()
                                        .p_6()
                                        .text_color(theme.muted_foreground)
                                        .child(t_jsx("This folder is empty.")),
                                )
                            });
                        div()
                            .id("archive-entries")
                            .debug_selector(|| "Archive entries".into())
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(table)
                            .into_any_element()
                    }
                };
                v_flex()
                    .size_full()
                    .min_h_0()
                    .child(header)
                    .child(div().flex_1().min_h_0().child(content))
                    .into_any_element()
            }
        };
        v_flex().size_full().min_h_0().child(body)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Archive, OpenError, ZipCrypto, rows};
    use std::io::Write;

    /// A deflated ZIP of `entries`, with their CRCs.
    pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let crc = crc.sum();
            let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            deflated.write_all(data).unwrap();
            let packed = deflated.finish().unwrap();
            let header = out.len() as u32;
            out.extend(0x0403_4b50u32.to_le_bytes());
            out.extend([20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0x5b]);
            out.extend(crc.to_le_bytes());
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(0u16.to_le_bytes());
            out.extend(name.as_bytes());
            out.extend(&packed);
            central.extend(0x0201_4b50u32.to_le_bytes());
            central.extend([20, 0, 20, 0, 0, 0, 8, 0, 0, 0, 0x21, 0x5b]);
            central.extend(crc.to_le_bytes());
            central.extend((packed.len() as u32).to_le_bytes());
            central.extend((data.len() as u32).to_le_bytes());
            central.extend((name.len() as u16).to_le_bytes());
            central.extend([0u8; 12]);
            central.extend(header.to_le_bytes());
            central.extend(name.as_bytes());
        }
        let offset = out.len() as u32;
        out.extend(&central);
        out.extend(0x0605_4b50u32.to_le_bytes());
        out.extend([0u8; 4]);
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn zip_members_list_and_read() {
        let archive = Archive::open(
            "a.zip",
            zip(&[("src/", b""), ("src/a.txt", b"hello hello hello"), ("README", b"hi")]),
            None,
        )
        .unwrap();
        assert_eq!(archive.entries.len(), 3);
        assert_eq!(archive.entries[0].modified, Some((2025, 9, 1)));
        let top = rows(&archive.entries, "");
        assert_eq!(top.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["src", "README"]);
        assert_eq!(top[0].size, 17);
        let inside = rows(&archive.entries, "src/");
        assert_eq!(inside.len(), 1);
        let entry = archive.entries[inside[0].entry.unwrap()].clone();
        assert_eq!(archive.read(&entry).unwrap(), b"hello hello hello");
    }

    #[test]
    fn gzip_holds_one_file_and_bad_bytes_say_so() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(b"log line").unwrap();
        let archive = Archive::open("server.log.gz", gz.finish().unwrap(), None).unwrap();
        assert_eq!(archive.entries[0].path, "server.log");
        assert_eq!(archive.read(&archive.entries[0].clone()).unwrap(), b"log line");
        assert!(matches!(
            Archive::open("x.zip", b"nope".to_vec(), None),
            Err(OpenError::Message(_))
        ));
    }

    #[test]
    fn zipcrypto_round_trips() {
        let mut encrypt = ZipCrypto::new(b"secret");
        let mut decrypt = ZipCrypto::new(b"secret");
        for byte in *b"plain text" {
            // Encryption is the mirror: the keys take the plain byte.
            let temp = (encrypt.0[2] | 2) & 0xffff;
            let cipher = byte ^ ((temp.wrapping_mul(temp ^ 1) >> 8) as u8);
            encrypt.update(byte);
            assert_eq!(decrypt.decrypt(cipher), byte);
        }
    }
}
