//! WOFF 2.0 fonts unpacked to sfnt tables (W3C WOFF2 §4–5): the table stream is Brotli, and the
//! `glyf`, `loca` and `hmtx` tables may arrive transformed, so they are rebuilt here.

use std::io::Read;

/// The largest unpacked table stream a 10 MB font may claim.
const MAX_UNPACKED: u64 = 128 * 1024 * 1024;

const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm",
    b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern",
    b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC",
    b"JSTF", b"MATH", b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar",
    b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty",
    b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat",
    b"Gloc", b"Feat", b"Sill",
];

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(count)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn i16(&mut self) -> Option<i16> {
        Some(self.u16()? as i16)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    /// `UIntBase128`.
    fn base128(&mut self) -> Option<u32> {
        let mut value: u32 = 0;
        for index in 0..5 {
            let byte = self.u8()?;
            if index == 0 && byte == 0x80 {
                return None;
            }
            if value & 0xfe00_0000 != 0 {
                return None;
            }
            value = (value << 7) | u32::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// `255UInt16`.
    fn u255(&mut self) -> Option<u16> {
        Some(match self.u8()? {
            253 => self.u16()?,
            255 => u16::from(self.u8()?) + 253,
            254 => u16::from(self.u8()?) + 506,
            code => u16::from(code),
        })
    }
}

struct Entry {
    tag: [u8; 4],
    original: usize,
    stored: usize,
    transformed: bool,
}

/// An sfnt's tables by tag.
type Tables = Vec<([u8; 4], Vec<u8>)>;

/// The flavor and tables of a WOFF2 font with one face.
pub fn tables(bytes: &[u8]) -> Option<(u32, Tables)> {
    let mut header = Reader::new(bytes);
    if header.take(4)? != b"wOF2" {
        return None;
    }
    let flavor = header.u32()?;
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return None;
    }
    let _length = header.u32()?;
    let count = usize::from(header.u16()?);
    header.take(2)?;
    let sfnt_size = header.u32()?;
    let compressed = header.u32()? as usize;
    header.take(24)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let flags = header.u8()?;
        let tag = match flags & 0x3f {
            63 => header.take(4)?.try_into().ok()?,
            index => *KNOWN_TAGS[usize::from(index)],
        };
        let version = flags >> 6;
        let original = header.base128()? as usize;
        let transformed = if &tag == b"glyf" || &tag == b"loca" {
            version == 0
        } else {
            version != 0
        };
        let stored = if transformed { header.base128()? as usize } else { original };
        entries.push(Entry {
            tag,
            original,
            stored,
            transformed,
        });
    }
    let stream = bytes.get(header.at..header.at.checked_add(compressed)?)?;
    let limit = u64::from(sfnt_size).clamp(1, MAX_UNPACKED);
    let mut unpacked = Vec::new();
    brotli_decompressor::Decompressor::new(stream, 4096)
        .take(MAX_UNPACKED.max(limit))
        .read_to_end(&mut unpacked)
        .ok()?;
    let mut data = Reader::new(&unpacked);
    let mut raw: Vec<(&Entry, &[u8])> = Vec::with_capacity(count);
    for entry in &entries {
        raw.push((entry, data.take(entry.stored)?));
    }
    let find = |tag: &[u8; 4]| raw.iter().find(|(e, _)| &e.tag == tag).map(|(_, d)| *d);
    let mut glyf_loca: Option<(Vec<u8>, Vec<u8>, Vec<i16>)> = None;
    if let Some((entry, data)) = raw.iter().find(|(e, _)| &e.tag == b"glyf")
        && entry.transformed
    {
        glyf_loca = Some(rebuild_glyf(data)?);
    }
    let mut out = Vec::with_capacity(count);
    for (entry, data) in &raw {
        let table = match (&entry.tag, entry.transformed, &glyf_loca) {
            (b"glyf", true, Some((glyf, _, _))) => glyf.clone(),
            (b"loca", true, Some((_, loca, _))) => {
                if loca.len() != entry.original {
                    return None;
                }
                loca.clone()
            }
            (b"hmtx", true, _) => {
                let mins = glyf_loca.as_ref().map(|(_, _, mins)| mins.as_slice())?;
                rebuild_hmtx(data, find(b"hhea")?, find(b"maxp")?, mins)?
            }
            (_, false, _) => data.to_vec(),
            _ => return None,
        };
        out.push((entry.tag, table));
    }
    Some((flavor, out))
}

/// The transformed `glyf` (§5.1) as plain `glyf` and `loca`, with each glyph's `xMin`.
fn rebuild_glyf(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<i16>)> {
    let mut header = Reader::new(data);
    header.take(2)?;
    let options = header.u16()?;
    let glyphs = usize::from(header.u16()?);
    let index_format = header.u16()?;
    let mut sizes = [0usize; 7];
    for size in &mut sizes {
        *size = header.u32()? as usize;
    }
    let mut streams = Vec::with_capacity(7);
    for size in sizes {
        streams.push(Reader::new(header.take(size)?));
    }
    let overlaps = if options & 1 != 0 {
        header.take(glyphs.div_ceil(8))
    } else {
        None
    };
    let [contours, points, flags, glyph_stream, composites, bboxes, instructions]: [Reader; 7] =
        streams.try_into().ok()?;
    let (mut contours, mut points, mut flags, mut glyph_stream, mut composites, mut bboxes, mut instructions) =
        (contours, points, flags, glyph_stream, composites, bboxes, instructions);
    let bbox_bitmap = bboxes.take(glyphs.div_ceil(32) * 4)?;
    let has_bbox = |glyph: usize| bbox_bitmap[glyph >> 3] & (0x80 >> (glyph & 7)) != 0;
    let overlapping =
        |glyph: usize| overlaps.is_some_and(|bits| bits[glyph >> 3] & (0x80 >> (glyph & 7)) != 0);
    let mut glyf = Vec::new();
    let mut offsets = Vec::with_capacity(glyphs + 1);
    let mut mins = Vec::with_capacity(glyphs);
    for glyph in 0..glyphs {
        offsets.push(glyf.len());
        let count = contours.i16()?;
        if count == 0 {
            if has_bbox(glyph) {
                return None;
            }
            mins.push(0);
            continue;
        }
        if count > 0 {
            let mut ends = Vec::with_capacity(count as usize);
            let mut total = 0usize;
            for _ in 0..count {
                total += usize::from(points.u255()?);
                ends.push(total.checked_sub(1)?);
            }
            let point_flags = flags.take(total)?;
            let coordinates = triplets(point_flags, &mut glyph_stream)?;
            let instruction_length = glyph_stream.u255()?;
            let code = instructions.take(usize::from(instruction_length))?;
            let bbox = if has_bbox(glyph) {
                [bboxes.i16()?, bboxes.i16()?, bboxes.i16()?, bboxes.i16()?]
            } else {
                let xs = coordinates.iter().map(|p| p.0);
                let ys = coordinates.iter().map(|p| p.1);
                [
                    xs.clone().min().unwrap_or(0) as i16,
                    ys.clone().min().unwrap_or(0) as i16,
                    xs.max().unwrap_or(0) as i16,
                    ys.max().unwrap_or(0) as i16,
                ]
            };
            mins.push(bbox[0]);
            glyf.extend(count.to_be_bytes());
            for value in bbox {
                glyf.extend(value.to_be_bytes());
            }
            for end in ends {
                glyf.extend(u16::try_from(end).ok()?.to_be_bytes());
            }
            glyf.extend(instruction_length.to_be_bytes());
            glyf.extend(code);
            let mut previous = (0i32, 0i32);
            let mut xs = Vec::with_capacity(total * 2);
            let mut ys = Vec::with_capacity(total * 2);
            for (index, (x, y, on_curve)) in coordinates.iter().enumerate() {
                let mut flag = u8::from(*on_curve);
                if index == 0 && overlapping(glyph) {
                    flag |= 0x40;
                }
                glyf.push(flag);
                xs.extend(i16::try_from(x - previous.0).ok()?.to_be_bytes());
                ys.extend(i16::try_from(y - previous.1).ok()?.to_be_bytes());
                previous = (*x, *y);
            }
            glyf.extend(xs);
            glyf.extend(ys);
        } else {
            if !has_bbox(glyph) {
                return None;
            }
            let bbox = [bboxes.i16()?, bboxes.i16()?, bboxes.i16()?, bboxes.i16()?];
            mins.push(bbox[0]);
            let start = composites.at;
            let mut with_instructions = false;
            loop {
                let flag = composites.u16()?;
                composites.take(2)?;
                composites.take(if flag & 0x0001 != 0 { 4 } else { 2 })?;
                if flag & 0x0008 != 0 {
                    composites.take(2)?;
                } else if flag & 0x0040 != 0 {
                    composites.take(4)?;
                } else if flag & 0x0080 != 0 {
                    composites.take(8)?;
                }
                with_instructions |= flag & 0x0100 != 0;
                if flag & 0x0020 == 0 {
                    break;
                }
            }
            let parts = composites.bytes.get(start..composites.at)?;
            glyf.extend((-1i16).to_be_bytes());
            for value in bbox {
                glyf.extend(value.to_be_bytes());
            }
            glyf.extend(parts);
            if with_instructions {
                let length = glyph_stream.u255()?;
                glyf.extend(length.to_be_bytes());
                glyf.extend(instructions.take(usize::from(length))?);
            }
        }
        glyf.resize(glyf.len().div_ceil(4) * 4, 0);
    }
    offsets.push(glyf.len());
    let mut loca = Vec::with_capacity(offsets.len() * 4);
    for offset in offsets {
        if index_format == 0 {
            loca.extend(u16::try_from(offset / 2).ok()?.to_be_bytes());
        } else {
            loca.extend(u32::try_from(offset).ok()?.to_be_bytes());
        }
    }
    Some((glyf, loca, mins))
}

/// `TripletDecode`: each point's absolute position and whether it is on the curve.
fn triplets(flags: &[u8], stream: &mut Reader) -> Option<Vec<(i32, i32, bool)>> {
    let signed = |flag: u8, value: i32| if flag & 1 != 0 { value } else { -value };
    let (mut x, mut y) = (0i32, 0i32);
    let mut out = Vec::with_capacity(flags.len());
    for &raw in flags {
        let on_curve = raw >> 7 == 0;
        let flag = raw & 0x7f;
        let (dx, dy) = if flag < 10 {
            let b = i32::from(stream.u8()?);
            (0, signed(flag, ((i32::from(flag) & 14) << 7) + b))
        } else if flag < 20 {
            let b = i32::from(stream.u8()?);
            (signed(flag, (((i32::from(flag) - 10) & 14) << 7) + b), 0)
        } else if flag < 84 {
            let b0 = i32::from(flag) - 20;
            let b1 = i32::from(stream.u8()?);
            (
                signed(flag, 1 + (b0 & 0x30) + (b1 >> 4)),
                signed(flag >> 1, 1 + ((b0 & 0x0c) << 2) + (b1 & 0x0f)),
            )
        } else if flag < 120 {
            let b0 = i32::from(flag) - 84;
            let (b1, b2) = (i32::from(stream.u8()?), i32::from(stream.u8()?));
            (
                signed(flag, 1 + ((b0 / 12) << 8) + b1),
                signed(flag >> 1, 1 + (((b0 % 12) >> 2) << 8) + b2),
            )
        } else if flag < 124 {
            let (b1, b2, b3) = (
                i32::from(stream.u8()?),
                i32::from(stream.u8()?),
                i32::from(stream.u8()?),
            );
            (signed(flag, (b1 << 4) + (b2 >> 4)), signed(flag >> 1, ((b2 & 0x0f) << 8) + b3))
        } else {
            let (a, b) = (i32::from(stream.u16()?), i32::from(stream.u16()?));
            (signed(flag, a), signed(flag >> 1, b))
        };
        x += dx;
        y += dy;
        out.push((x, y, on_curve));
    }
    Some(out)
}

/// The transformed `hmtx` (§5.4): left side bearings left out come from the glyphs' `xMin`.
fn rebuild_hmtx(data: &[u8], hhea: &[u8], maxp: &[u8], mins: &[i16]) -> Option<Vec<u8>> {
    let metrics = usize::from(u16::from_be_bytes(hhea.get(34..36)?.try_into().ok()?));
    let glyphs = usize::from(u16::from_be_bytes(maxp.get(4..6)?.try_into().ok()?));
    if metrics == 0 || metrics > glyphs || mins.len() < glyphs {
        return None;
    }
    let mut reader = Reader::new(data);
    let flags = reader.u8()?;
    let mut advances = Vec::with_capacity(metrics);
    for _ in 0..metrics {
        advances.push(reader.u16()?);
    }
    let mut out = Vec::with_capacity(metrics * 4 + (glyphs - metrics) * 2);
    for (glyph, advance) in advances.iter().enumerate() {
        let bearing = if flags & 1 == 0 { reader.i16()? } else { mins[glyph] };
        out.extend(advance.to_be_bytes());
        out.extend(bearing.to_be_bytes());
    }
    for min in mins.iter().take(glyphs).skip(metrics) {
        let bearing = if flags & 2 == 0 { reader.i16()? } else { *min };
        out.extend(bearing.to_be_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::tables;

    const WOFF2: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/node_modules/katex/dist/fonts/KaTeX_Caligraphic-Regular.woff2"
    ));
    const TTF: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/node_modules/katex/dist/fonts/KaTeX_Caligraphic-Regular.ttf"
    ));

    /// Each glyph's contour ends, instructions, points and bounds, from plain `glyf` and `loca`.
    fn outlines(tables: &[([u8; 4], Vec<u8>)]) -> Vec<Vec<i32>> {
        let find = |tag: &[u8; 4]| &tables.iter().find(|(t, _)| t == tag).unwrap().1;
        let (glyf, loca, head) = (find(b"glyf"), find(b"loca"), find(b"head"));
        let long = head[50..52] == [0, 1];
        let offset = |i: usize| {
            if long {
                u32::from_be_bytes(loca[i * 4..i * 4 + 4].try_into().unwrap()) as usize
            } else {
                u16::from_be_bytes(loca[i * 2..i * 2 + 2].try_into().unwrap()) as usize * 2
            }
        };
        let count = loca.len() / if long { 4 } else { 2 } - 1;
        (0..count)
            .map(|glyph| {
                let data = &glyf[offset(glyph)..offset(glyph + 1)];
                if data.is_empty() {
                    return Vec::new();
                }
                let word = |at: usize| i16::from_be_bytes([data[at], data[at + 1]]) as i32;
                let contours = word(0);
                let mut out: Vec<i32> = (0..5).map(|i| word(i * 2)).collect();
                if contours < 0 {
                    return out;
                }
                let mut at = 10;
                let mut ends = Vec::new();
                for _ in 0..contours {
                    ends.push(word(at));
                    at += 2;
                }
                let points = ends.last().map_or(0, |e| e + 1) as usize;
                let length = word(at) as usize;
                out.extend(&ends);
                out.extend(data[at + 2..at + 2 + length].iter().map(|b| *b as i32));
                at += 2 + length;
                let mut flags = Vec::new();
                while flags.len() < points {
                    let flag = data[at];
                    at += 1;
                    flags.push(flag);
                    if flag & 8 != 0 {
                        let repeat = data[at];
                        at += 1;
                        flags.extend(std::iter::repeat_n(flag, repeat as usize));
                    }
                }
                let mut axis = |short: u8, same: u8| {
                    let mut value = 0;
                    let mut values = Vec::new();
                    for flag in &flags {
                        if flag & short != 0 {
                            let delta = data[at] as i32;
                            at += 1;
                            value += if flag & same != 0 { delta } else { -delta };
                        } else if flag & same == 0 {
                            value += word(at);
                            at += 2;
                        }
                        values.push(value);
                    }
                    values
                };
                let xs = axis(2, 16);
                let ys = axis(4, 32);
                for ((flag, x), y) in flags.iter().zip(xs).zip(ys) {
                    out.extend([(flag & 1) as i32, x, y]);
                }
                out
            })
            .collect()
    }

    #[test]
    fn woff2_glyphs_match_the_same_font_as_truetype() {
        let (flavor, unpacked) = tables(WOFF2).expect("decodes");
        let (_, plain) = super::super::font::tables(TTF).unwrap();
        assert_eq!(flavor, 0x0001_0000);
        for tag in [b"cmap", b"hhea", b"maxp", b"name", b"post", b"hmtx"] {
            let ours = &unpacked.iter().find(|(t, _)| t == tag).unwrap().1;
            let theirs = &plain.iter().find(|(t, _)| t == tag).unwrap().1;
            assert_eq!(ours, theirs, "{}", String::from_utf8_lossy(tag));
        }
        let (ours, theirs) = (outlines(&unpacked), outlines(&plain));
        assert_eq!(ours.len(), theirs.len());
        assert!(ours.iter().filter(|g| !g.is_empty()).count() > 10);
        assert_eq!(ours, theirs);
        assert!(super::super::font::renamed(WOFF2, "T3 Font Preview 9").is_some());
        assert!(tables(b"wOF2").is_none());
    }
}
