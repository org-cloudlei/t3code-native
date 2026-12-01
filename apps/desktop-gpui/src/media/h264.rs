//! H.264 framing for the Device panel's feeds (`client-runtime/src/device/stream.ts`): serve-sim's
//! AVCC envelopes, serve-emu's SEMU packets, and the conversions between the avcC record,
//! length-prefixed NAL units and the Annex B byte stream every platform decoder here takes.

/// `AvccChunk["type"]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    /// The avcC record (`AVCDecoderConfigurationRecord`).
    Description,
    Keyframe,
    Delta,
    /// A JPEG of the screen, shown until video decodes.
    Seed,
    /// Simlock's final frame on a lease that ended, carrying `{ reason }`.
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub kind: ChunkKind,
    pub payload: Vec<u8>,
}

/// `AvccDemuxer`: 4-byte big-endian lengths, then a tag byte and the payload.
#[derive(Default)]
pub struct AvccDemuxer {
    buffer: Vec<u8>,
}

impl AvccDemuxer {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Chunk> {
        self.buffer.extend_from_slice(bytes);
        let mut chunks = Vec::new();
        let mut offset = 0;
        while self.buffer.len() - offset >= 4 {
            let length = u32::from_be_bytes([
                self.buffer[offset],
                self.buffer[offset + 1],
                self.buffer[offset + 2],
                self.buffer[offset + 3],
            ]) as usize;
            if self.buffer.len() - offset - 4 < length {
                break;
            }
            if length >= 1 {
                let kind = match self.buffer[offset + 4] {
                    1 => Some(ChunkKind::Description),
                    2 => Some(ChunkKind::Keyframe),
                    3 => Some(ChunkKind::Delta),
                    4 => Some(ChunkKind::Seed),
                    7 => Some(ChunkKind::End),
                    _ => None,
                };
                if let Some(kind) = kind {
                    chunks.push(Chunk {
                        kind,
                        payload: self.buffer[offset + 5..offset + 4 + length].to_vec(),
                    });
                }
            }
            offset += 4 + length;
        }
        self.buffer.drain(..offset);
        chunks
    }
}

/// `avcCodecString`: the profile, constraints and level of an avcC record or SPS.
pub fn codec_string(bytes: &[u8]) -> String {
    if bytes.len() < 4 {
        return "avc1.42E01E".into();
    }
    format!("avc1.{:02x}{:02x}{:02x}", bytes[1], bytes[2], bytes[3])
}

/// `parseSemuPacket`: serve-emu's 16-byte header, when present.
pub struct SemuPacket<'a> {
    pub data: &'a [u8],
    pub key: Option<bool>,
}

const SEMU_MAGIC: u32 = 0x5345_4d55;

pub fn parse_semu(raw: &[u8]) -> SemuPacket<'_> {
    if raw.len() > 16
        && u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) == SEMU_MAGIC
        && raw[4] == 1
    {
        return SemuPacket {
            data: &raw[16..],
            key: Some(raw[5] & 1 != 0),
        };
    }
    SemuPacket { data: raw, key: None }
}

/// Each NAL unit of an Annex B access unit, without its start code.
pub fn nal_units(buf: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 2 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            let code = if buf[i + 2] == 1 {
                3
            } else if i + 3 < buf.len() && buf[i + 2] == 0 && buf[i + 3] == 1 {
                4
            } else {
                0
            };
            if code > 0 {
                starts.push((i, i + code));
                i += code;
                continue;
            }
        }
        i += 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(index, &(_, start))| {
            let end = starts.get(index + 1).map_or(buf.len(), |&(next, _)| next);
            &buf[start..end]
        })
        .filter(|unit| !unit.is_empty())
        .collect()
}

/// `scanAccessUnit`: whether an Annex B unit holds an IDR slice, and its SPS.
pub fn scan(buf: &[u8]) -> (bool, Option<&[u8]>) {
    let mut key = false;
    let mut sps = None;
    for unit in nal_units(buf) {
        match unit[0] & 0x1f {
            5 => key = true,
            7 if sps.is_none() => sps = Some(unit),
            _ => {}
        }
    }
    (key, sps)
}

const START: [u8; 4] = [0, 0, 0, 1];

/// The SPS and PPS of an avcC record, as Annex B units to put before the next keyframe.
pub fn avcc_parameter_sets(record: &[u8]) -> Option<Vec<u8>> {
    if record.len() < 7 || record[0] != 1 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 5;
    let sps_count = record[at] & 0x1f;
    at += 1;
    for _ in 0..sps_count {
        let length = u16::from_be_bytes([*record.get(at)?, *record.get(at + 1)?]) as usize;
        out.extend_from_slice(&START);
        out.extend_from_slice(record.get(at + 2..at + 2 + length)?);
        at += 2 + length;
    }
    let pps_count = *record.get(at)?;
    at += 1;
    for _ in 0..pps_count {
        let length = u16::from_be_bytes([*record.get(at)?, *record.get(at + 1)?]) as usize;
        out.extend_from_slice(&START);
        out.extend_from_slice(record.get(at + 2..at + 2 + length)?);
        at += 2 + length;
    }
    Some(out)
}

/// The NAL length size an avcC record declares (1, 2 or 4 bytes).
pub fn avcc_length_size(record: &[u8]) -> usize {
    record.get(4).map_or(4, |byte| (byte & 3) as usize + 1)
}

/// Length-prefixed NAL units (an AVCC sample) as Annex B.
pub fn avcc_to_annex_b(sample: &[u8], length_size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(sample.len() + 16);
    let mut at = 0;
    while at < sample.len() {
        let mut length = 0usize;
        for byte in sample.get(at..at + length_size)? {
            length = (length << 8) | *byte as usize;
        }
        at += length_size;
        out.extend_from_slice(&START);
        out.extend_from_slice(sample.get(at..at + length)?);
        at += length;
    }
    Some(out)
}

/// Annex B NAL units as 4-byte length-prefixed ones, as VideoToolbox decodes them, with the SPS
/// and PPS kept apart for its format description.
#[cfg(any(target_os = "macos", test))]
pub struct Avcc {
    pub sps: Option<Vec<u8>>,
    pub pps: Option<Vec<u8>>,
    pub sample: Vec<u8>,
}

#[cfg(any(target_os = "macos", test))]
pub fn annex_b_to_avcc(unit: &[u8]) -> Avcc {
    let mut avcc = Avcc {
        sps: None,
        pps: None,
        sample: Vec::with_capacity(unit.len()),
    };
    for nal in nal_units(unit) {
        match nal[0] & 0x1f {
            7 => avcc.sps = Some(nal.to_vec()),
            8 => avcc.pps = Some(nal.to_vec()),
            // Access unit delimiters and SEI carry nothing a decoder needs.
            9 | 6 => {}
            _ => {
                avcc.sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                avcc.sample.extend_from_slice(nal);
            }
        }
    }
    avcc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 1) as u32).to_be_bytes().to_vec();
        out.push(tag);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn the_demuxer_reassembles_envelopes_split_across_reads() {
        let mut demuxer = AvccDemuxer::default();
        let bytes = [
            envelope(1, &[1, 0x64, 0x00, 0x1f]),
            envelope(2, &[9, 9, 9]),
            envelope(0x7f, &[0]),
            envelope(3, &[4]),
        ]
        .concat();
        let mut chunks = demuxer.push(&bytes[..7]);
        chunks.extend(demuxer.push(&bytes[7..]));
        let kinds: Vec<ChunkKind> = chunks.iter().map(|c| c.kind).collect();
        assert_eq!(kinds, [ChunkKind::Description, ChunkKind::Keyframe, ChunkKind::Delta]);
        assert_eq!(chunks[0].payload, [1, 0x64, 0x00, 0x1f]);
        assert_eq!(chunks[1].payload, [9, 9, 9]);
    }

    #[test]
    fn codec_strings_come_from_the_avcc_record() {
        assert_eq!(codec_string(&[1, 0x64, 0x00, 0x1f]), "avc1.64001f");
        assert_eq!(codec_string(&[1]), "avc1.42E01E");
    }

    #[test]
    fn semu_headers_carry_the_keyframe_flag() {
        let mut raw = vec![0x53, 0x45, 0x4d, 0x55, 1, 1, 0, 0];
        raw.extend_from_slice(&123_456u64.to_be_bytes());
        raw.extend_from_slice(&[7, 8, 9]);
        let packet = parse_semu(&raw);
        assert_eq!(packet.key, Some(true));
        assert_eq!(packet.data, [7, 8, 9]);
        let bare = parse_semu(&[0, 0, 1, 0x65]);
        assert_eq!(bare.key, None);
        assert_eq!(bare.data.len(), 4);
    }

    #[test]
    fn scans_find_the_sps_and_idr_units() {
        let unit = [0, 0, 0, 1, 0x67, 0x64, 0x00, 0x1f, 0, 0, 1, 0x65, 0xaa];
        let (key, sps) = scan(&unit);
        assert!(key);
        assert_eq!(sps.map(codec_string).as_deref(), Some("avc1.64001f"));
        assert!(!scan(&[0, 0, 1, 0x41, 0x00]).0);
    }

    #[test]
    fn avcc_and_annex_b_convert_both_ways() {
        // avcC: version, profile, compat, level, 0xff (4-byte lengths), one SPS, one PPS.
        let record = [1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 3, 0x67, 0x64, 0x1f, 1, 0, 2, 0x68, 0xee];
        assert_eq!(avcc_length_size(&record), 4);
        let sets = avcc_parameter_sets(&record).unwrap();
        assert_eq!(sets, [0, 0, 0, 1, 0x67, 0x64, 0x1f, 0, 0, 0, 1, 0x68, 0xee]);
        let sample = [0, 0, 0, 2, 0x65, 0xaa, 0, 0, 0, 1, 0x41];
        let annex_b = avcc_to_annex_b(&sample, 4).unwrap();
        assert_eq!(annex_b, [0, 0, 0, 1, 0x65, 0xaa, 0, 0, 0, 1, 0x41]);
        assert!(avcc_to_annex_b(&[0, 0, 0, 9, 1], 4).is_none());

        let joined = [sets.clone(), annex_b].concat();
        let avcc = annex_b_to_avcc(&joined);
        assert_eq!(avcc.sps.as_deref(), Some(&[0x67, 0x64, 0x1f][..]));
        assert_eq!(avcc.pps.as_deref(), Some(&[0x68, 0xee][..]));
        assert_eq!(avcc.sample, sample);
    }
}
