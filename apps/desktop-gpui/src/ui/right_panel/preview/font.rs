//! `FontViewer`: a specimen of a font file, the alphabet, digits and the pangram at five sizes.
//! The font joins the app's text system under a family name of its own, so a preview can never
//! stand in for a font the app uses; WOFF and WOFF2 tables are unpacked to the plain sfnt first.

use super::{Target, fetch, loading};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;
use std::borrow::Cow;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};

/// `MAX_FONT_BYTES`.
const MAX_FONT_BYTES: u64 = 10 * 1024 * 1024;
const SAMPLE: &str = "The quick brown fox jumps over the lazy dog.";
const SIZES: [f32; 5] = [12., 16., 24., 40., 64.];

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

type Tables = Vec<([u8; 4], Vec<u8>)>;

/// The sfnt version and tables of a TrueType or OpenType font, or of a WOFF one unpacked.
pub fn tables(bytes: &[u8]) -> Option<(u32, Tables)> {
    let signature = u32_at(bytes, 0)?;
    if signature == u32::from_be_bytes(*b"wOF2") {
        return super::woff2::tables(bytes);
    }
    if signature == u32::from_be_bytes(*b"wOFF") {
        let flavor = u32_at(bytes, 4)?;
        let count = usize::from(u16_at(bytes, 12)?);
        let mut tables = Vec::with_capacity(count);
        for index in 0..count {
            let entry = 44 + index * 20;
            let tag: [u8; 4] = bytes.get(entry..entry + 4)?.try_into().ok()?;
            let offset = u32_at(bytes, entry + 4)? as usize;
            let compressed = u32_at(bytes, entry + 8)? as usize;
            let original = u32_at(bytes, entry + 12)? as usize;
            let data = bytes.get(offset..offset.checked_add(compressed)?)?;
            let data = if compressed < original {
                let mut out = Vec::with_capacity(original);
                flate2::read::ZlibDecoder::new(data)
                    .take(original as u64)
                    .read_to_end(&mut out)
                    .ok()?;
                out
            } else {
                data.to_vec()
            };
            tables.push((tag, data));
        }
        return Some((flavor, tables));
    }
    if ![0x0001_0000, u32::from_be_bytes(*b"OTTO"), u32::from_be_bytes(*b"true")]
        .contains(&signature)
    {
        return None;
    }
    let count = usize::from(u16_at(bytes, 4)?);
    let mut tables = Vec::with_capacity(count);
    for index in 0..count {
        let record = 12 + index * 16;
        let tag: [u8; 4] = bytes.get(record..record + 4)?.try_into().ok()?;
        let offset = u32_at(bytes, record + 8)? as usize;
        let length = u32_at(bytes, record + 12)? as usize;
        tables.push((tag, bytes.get(offset..offset.checked_add(length)?)?.to_vec()));
    }
    Some((signature, tables))
}

/// A `name` table naming the face `family`, Regular, in Windows Unicode records.
fn name_table(family: &str) -> Vec<u8> {
    let postscript: String = family.chars().filter(|c| !c.is_whitespace()).collect();
    let names: [(u16, &str); 5] = [
        (1, family),
        (2, "Regular"),
        (3, family),
        (4, family),
        (6, &postscript),
    ];
    let strings: Vec<Vec<u8>> = names
        .iter()
        .map(|(_, text)| text.encode_utf16().flat_map(u16::to_be_bytes).collect())
        .collect();
    let mut table = Vec::new();
    table.extend(0u16.to_be_bytes());
    table.extend((names.len() as u16).to_be_bytes());
    table.extend((6 + 12 * names.len() as u16).to_be_bytes());
    let mut offset = 0u16;
    for ((id, _), string) in names.iter().zip(&strings) {
        for value in [3u16, 1, 0x0409, *id, string.len() as u16, offset] {
            table.extend(value.to_be_bytes());
        }
        offset += string.len() as u16;
    }
    for string in strings {
        table.extend(string);
    }
    table
}

/// The tables written back as one sfnt font.
fn build(version: u32, mut tables: Tables) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| *tag);
    let count = tables.len() as u16;
    let entry_selector = 15 - count.max(1).leading_zeros() as u16;
    let search_range = (1u16 << entry_selector) * 16;
    let mut out = Vec::new();
    out.extend(version.to_be_bytes());
    for value in [count, search_range, entry_selector, count * 16 - search_range] {
        out.extend(value.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend(tag);
        out.extend(checksum(data).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        offset += data.len().div_ceil(4) * 4;
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    out
}

/// The font renamed to `family`, ready for the text system.
pub fn renamed(bytes: &[u8], family: &str) -> Option<Vec<u8>> {
    let (version, mut tables) = tables(bytes)?;
    if !tables.iter().any(|(tag, _)| tag == b"cmap") {
        return None;
    }
    tables.retain(|(tag, _)| tag != b"name");
    tables.push((*b"name", name_table(family)));
    Some(build(version, tables))
}

static NEXT_FAMILY: AtomicUsize = AtomicUsize::new(1);

enum Status {
    Loading,
    Failed(String),
    Ready(SharedString),
}

pub struct FontPreview {
    status: Status,
    scroll: ScrollHandle,
    _load: Task<()>,
}

impl FontPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        let reply = fetch::bytes(target.resource(false, false), MAX_FONT_BYTES, cx);
        let load = cx.spawn(async move |this, cx| {
            let status = match reply.recv().await {
                Ok(Ok(bytes)) => {
                    let family = format!(
                        "T3 Font Preview {}",
                        NEXT_FAMILY.fetch_add(1, Ordering::Relaxed)
                    );
                    match renamed(&bytes, &family) {
                        Some(font) => {
                            let added = cx.update(|cx| {
                                cx.text_system().add_fonts(vec![Cow::Owned(font)]).is_ok()
                            });
                            if added {
                                Status::Ready(family.into())
                            } else {
                                Status::Failed("The font could not be decoded.".into())
                            }
                        }
                        None => Status::Failed("The font is damaged or unsupported.".into()),
                    }
                }
                Ok(Err(error)) if error.starts_with("Previews are limited") => {
                    Status::Failed("Font previews are limited to 10 MB.".into())
                }
                Ok(Err(_)) => Status::Failed("The font could not be loaded.".into()),
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.status = status;
                cx.notify();
            });
        });
        Self {
            status: Status::Loading,
            scroll: ScrollHandle::new(),
            _load: load,
        }
    }
}

impl Render for FontPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let family = match &self.status {
            Status::Loading => return loading(cx),
            Status::Failed(error) => {
                return super::unsupported(
                    "",
                    Some(crate::i18n::t_with(
                        "{error} Save it to open in another app.",
                        &[("error", &crate::i18n::t(error))],
                    )),
                    cx,
                );
            }
            Status::Ready(family) => family.clone(),
        };
        // The specimen's block margins, collapsed as the page's are: `h1` 0.67em, `p` 1em.
        let gap = |px_: f32| div().h(px(px_)).flex_none();
        let line = |size: f32| (size * 1.4).round();
        let mono = theme.mono_font_family.clone();
        let sample = crate::i18n::t(SAMPLE);
        let mut column = v_flex()
            .w_full()
            .p(px(32.))
            .font_family(family.clone())
            .text_color(theme.foreground)
            .child(gap(26.8))
            .child(
                div()
                    .tw(40., 46.)
                    .font_weight(FontWeight::NORMAL)
                    .child(crate::i18n::t("Font preview")),
            )
            .child(gap(26.8))
            .child(
                div()
                    .tw(24., line(24.))
                    .child("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
                    .child("abcdefghijklmnopqrstuvwxyz")
                    .child("0123456789 !?&@#%(){}[]"),
            );
        let mut previous = 24f32;
        for size in SIZES {
            column = column.child(gap(previous.max(size))).child(
                v_flex()
                    .child(
                        div()
                            .mb(px(8.))
                            .font_family(mono.clone())
                            .tw(12., 14.)
                            .opacity(0.6)
                            .child(format!("{size} px")),
                    )
                    .child(div().tw(size, line(size)).child(sample.clone())),
            );
            previous = size;
        }
        div()
            .id("font-specimen")
            .debug_selector(|| "Font preview".into())
            .size_full()
            .bg(theme.background)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(column.child(gap(previous)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{build, renamed, tables};

    fn font() -> Vec<u8> {
        build(
            0x0001_0000,
            vec![
                (*b"cmap", vec![0, 0, 0, 0]),
                (*b"name", vec![1, 2, 3]),
                (*b"head", vec![9; 54]),
            ],
        )
    }

    #[test]
    fn a_renamed_font_keeps_its_tables_and_gets_a_name() {
        let renamed = renamed(&font(), "T3 Font Preview 1").unwrap();
        let (version, tables) = tables(&renamed).unwrap();
        assert_eq!(version, 0x0001_0000);
        let tags: Vec<&[u8; 4]> = tables.iter().map(|(tag, _)| tag).collect();
        assert_eq!(tags, [b"cmap", b"head", b"name"]);
        let name = &tables[2].1;
        // Five Windows records; the family is UTF-16BE.
        assert_eq!(u16::from_be_bytes([name[2], name[3]]), 5);
        let family: Vec<u8> = "T3".encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert!(name.windows(family.len()).any(|w| w == family.as_slice()));
        assert_eq!(tables[1].1, vec![9; 54]);
    }

    #[test]
    fn woff_tables_unpack() {
        let sfnt = font();
        let (_, plain) = tables(&sfnt).unwrap();
        // WOFF 1.0 with the tables stored as they are.
        let mut woff = Vec::new();
        woff.extend(b"wOFF");
        woff.extend(0x0001_0000u32.to_be_bytes());
        woff.extend([0u8; 4]);
        woff.extend((plain.len() as u16).to_be_bytes());
        woff.resize(44, 0);
        let mut offset = 44 + 20 * plain.len();
        let mut data: Vec<u8> = Vec::new();
        for (tag, table) in &plain {
            woff.extend(tag);
            woff.extend((offset as u32).to_be_bytes());
            woff.extend((table.len() as u32).to_be_bytes());
            woff.extend((table.len() as u32).to_be_bytes());
            woff.extend([0u8; 4]);
            data.extend(table);
            offset += table.len();
        }
        woff.extend(data);
        let (version, unpacked) = tables(&woff).unwrap();
        assert_eq!(version, 0x0001_0000);
        assert_eq!(unpacked, plain);
        assert!(tables(b"wOF2....").is_none());
    }
}
