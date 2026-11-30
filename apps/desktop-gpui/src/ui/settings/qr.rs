//! QR codes as `ui/qr-code.tsx` draws them: Project Nayuki's encoder
//! (`packages/shared/src/qrCode.ts`) for byte-mode text, the mode every URL takes there, and
//! one crisp square per dark module on white.

use gpui_kit::*;

/// The levels `QRCodeSvg` callers ask for or get boosted to; `LOW` is never used here.
#[derive(Clone, Copy)]
pub enum Ecc {
    Medium,
    Quartile,
    High,
}

impl Ecc {
    /// The row of the tables below, which start at `LOW`.
    fn ordinal(self) -> usize {
        self as usize + 1
    }

    fn format_bits(self) -> u32 {
        match self {
            Ecc::Medium => 0,
            Ecc::Quartile => 3,
            Ecc::High => 2,
        }
    }
}

const ECC_CODEWORDS_PER_BLOCK: [[i32; 41]; 4] = [
    [
        -1, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28,
        30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        -1, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        -1, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30,
        30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        -1, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];

const NUM_ERROR_CORRECTION_BLOCKS: [[i32; 41]; 4] = [
    [
        -1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12,
        13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
    ],
    [
        -1, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21,
        23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
    ],
    [
        -1, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27,
        29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68,
    ],
    [
        -1, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32,
        35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81,
    ],
];

pub struct Qr {
    pub size: usize,
    modules: Vec<bool>,
    function: Vec<bool>,
    version: usize,
    ecc: Ecc,
}

fn raw_data_modules(version: usize) -> usize {
    let mut result = (16 * version + 128) * version + 64;
    if version >= 2 {
        let align = version / 7 + 2;
        result -= (25 * align - 10) * align - 55;
        if version >= 7 {
            result -= 36;
        }
    }
    result
}

fn data_codewords(version: usize, ecc: Ecc) -> usize {
    raw_data_modules(version) / 8
        - (ECC_CODEWORDS_PER_BLOCK[ecc.ordinal()][version]
            * NUM_ERROR_CORRECTION_BLOCKS[ecc.ordinal()][version]) as usize
}

fn rs_multiply(x: u8, y: u8) -> u8 {
    let mut z: u32 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11d);
        z ^= ((u32::from(y) >> i) & 1) * u32::from(x);
    }
    z as u8
}

fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = rs_multiply(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = rs_multiply(root, 0x02);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &byte in data {
        let factor = byte ^ result.remove(0);
        result.push(0);
        for (slot, &coefficient) in result.iter_mut().zip(divisor) {
            *slot ^= rs_multiply(coefficient, factor);
        }
    }
    result
}

fn bit(value: u32, index: u32) -> bool {
    (value >> index) & 1 != 0
}

/// `QrCode.encodeText` for text that `QrSegment.makeSegments` puts in byte mode, with the
/// error correction boosted as far as the version allows.
pub fn encode(text: &str, ecc: Ecc) -> Option<Qr> {
    let data = text.as_bytes();
    let (version, used) = (1..=40).find_map(|version: usize| {
        let count_bits = if version < 10 { 8 } else { 16 };
        let used = 4 + count_bits + data.len() * 8;
        (data.len() < (1 << count_bits) && used <= data_codewords(version, ecc) * 8)
            .then_some((version, used))
    })?;
    let mut ecc = ecc;
    for boosted in [Ecc::Medium, Ecc::Quartile, Ecc::High] {
        if used <= data_codewords(version, boosted) * 8 {
            ecc = boosted;
        }
    }
    let mut bits: Vec<bool> = Vec::new();
    let push = |value: u32, len: u32, bits: &mut Vec<bool>| {
        for i in (0..len).rev() {
            bits.push(bit(value, i));
        }
    };
    push(0x4, 4, &mut bits);
    push(
        data.len() as u32,
        if version < 10 { 8 } else { 16 },
        &mut bits,
    );
    for &byte in data {
        push(u32::from(byte), 8, &mut bits);
    }
    let capacity = data_codewords(version, ecc) * 8;
    push(0, (capacity - bits.len()).min(4) as u32, &mut bits);
    push(0, ((8 - bits.len() % 8) % 8) as u32, &mut bits);
    let mut pad = 0xec;
    while bits.len() < capacity {
        push(pad, 8, &mut bits);
        pad ^= 0xec ^ 0x11;
    }
    let codewords: Vec<u8> = bits
        .chunks(8)
        .map(|chunk| chunk.iter().fold(0u8, |byte, &b| (byte << 1) | u8::from(b)))
        .collect();
    let size = version * 4 + 17;
    let mut qr = Qr {
        size,
        modules: vec![false; size * size],
        function: vec![false; size * size],
        version,
        ecc,
    };
    qr.draw_function_patterns();
    let all = qr.add_ecc_and_interleave(&codewords);
    qr.draw_codewords(&all);
    let mut best = (u32::MAX, 0);
    for mask in 0..8 {
        qr.apply_mask(mask);
        qr.draw_format_bits(mask);
        let penalty = qr.penalty();
        if penalty < best.0 {
            best = (penalty, mask);
        }
        qr.apply_mask(mask);
    }
    qr.apply_mask(best.1);
    qr.draw_format_bits(best.1);
    Some(qr)
}

impl Qr {
    pub fn module(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    fn set_function(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.size + x] = dark;
        self.function[y * self.size + x] = true;
    }

    fn draw_function_patterns(&mut self) {
        for i in 0..self.size {
            self.set_function(6, i, i % 2 == 0);
            self.set_function(i, 6, i % 2 == 0);
        }
        let size = self.size as isize;
        for (x, y) in [(3, 3), (size - 4, 3), (3, size - 4)] {
            for dy in -4isize..=4 {
                for dx in -4isize..=4 {
                    let distance = dx.abs().max(dy.abs());
                    let (xx, yy) = (x + dx, y + dy);
                    if (0..size).contains(&xx) && (0..size).contains(&yy) {
                        self.set_function(xx as usize, yy as usize, distance != 2 && distance != 4);
                    }
                }
            }
        }
        let positions = self.alignment_positions();
        let last = positions.len().saturating_sub(1);
        for (i, &x) in positions.iter().enumerate() {
            for (j, &y) in positions.iter().enumerate() {
                if (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0) {
                    continue;
                }
                for dy in -2isize..=2 {
                    for dx in -2isize..=2 {
                        self.set_function(
                            (x as isize + dx) as usize,
                            (y as isize + dy) as usize,
                            dx.abs().max(dy.abs()) != 1,
                        );
                    }
                }
            }
        }
        self.draw_format_bits(0);
        self.draw_version();
    }

    fn alignment_positions(&self) -> Vec<usize> {
        if self.version == 1 {
            return Vec::new();
        }
        let count = self.version / 7 + 2;
        let step = if self.version == 32 {
            26
        } else {
            (self.version * 4 + 4).div_ceil(count * 2 - 2) * 2
        };
        let mut result = vec![6];
        let mut position = self.size - 7;
        while result.len() < count {
            result.insert(1, position);
            position -= step;
        }
        result
    }

    fn draw_format_bits(&mut self, mask: u32) {
        let data = (self.ecc.format_bits() << 3) | mask;
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        for i in 0..=5 {
            self.set_function(8, i, bit(bits, i as u32));
        }
        self.set_function(8, 7, bit(bits, 6));
        self.set_function(8, 8, bit(bits, 7));
        self.set_function(7, 8, bit(bits, 8));
        for i in 9..15 {
            self.set_function(14 - i, 8, bit(bits, i as u32));
        }
        let size = self.size;
        for i in 0..8 {
            self.set_function(size - 1 - i, 8, bit(bits, i as u32));
        }
        for i in 8..15 {
            self.set_function(8, size - 15 + i, bit(bits, i as u32));
        }
        self.set_function(8, size - 8, true);
    }

    fn draw_version(&mut self) {
        if self.version < 7 {
            return;
        }
        let mut rem = self.version as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1f25);
        }
        let bits = ((self.version as u32) << 12) | rem;
        for i in 0..18 {
            let dark = bit(bits, i);
            let a = self.size - 11 + (i as usize % 3);
            let b = i as usize / 3;
            self.set_function(a, b, dark);
            self.set_function(b, a, dark);
        }
    }

    fn add_ecc_and_interleave(&self, data: &[u8]) -> Vec<u8> {
        let (version, ecc) = (self.version, self.ecc.ordinal());
        let blocks_count = NUM_ERROR_CORRECTION_BLOCKS[ecc][version] as usize;
        let ecc_len = ECC_CODEWORDS_PER_BLOCK[ecc][version] as usize;
        let raw = raw_data_modules(version) / 8;
        let short_blocks = blocks_count - raw % blocks_count;
        let short_len = raw / blocks_count;
        let divisor = rs_divisor(ecc_len);
        let mut blocks: Vec<Vec<u8>> = Vec::new();
        let mut k = 0;
        for i in 0..blocks_count {
            let len = short_len - ecc_len + usize::from(i >= short_blocks);
            let mut block = data[k..k + len].to_vec();
            k += len;
            let remainder = rs_remainder(&block, &divisor);
            if i < short_blocks {
                block.push(0);
            }
            block.extend(remainder);
            blocks.push(block);
        }
        let mut result = Vec::with_capacity(raw);
        for i in 0..blocks[0].len() {
            for (j, block) in blocks.iter().enumerate() {
                if i != short_len - ecc_len || j >= short_blocks {
                    result.push(block[i]);
                }
            }
        }
        result
    }

    fn draw_codewords(&mut self, data: &[u8]) {
        let size = self.size;
        let mut i = 0;
        let mut right = size as isize - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = ((right + 1) & 2) == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    if !self.function[y * size + x] && i < data.len() * 8 {
                        self.modules[y * size + x] =
                            bit(u32::from(data[i >> 3]), 7 - (i as u32 & 7));
                        i += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u32) {
        let size = self.size;
        for y in 0..size {
            for x in 0..size {
                let invert = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => (x * y) % 2 + (x * y) % 3 == 0,
                    6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                    _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                };
                if !self.function[y * size + x] && invert {
                    self.modules[y * size + x] ^= true;
                }
            }
        }
    }

    fn penalty(&self) -> u32 {
        let size = self.size;
        let mut result = 0;
        for transpose in [false, true] {
            for a in 0..size {
                let mut run_color = false;
                let mut run = 0;
                let mut history = [0usize; 7];
                for b in 0..size {
                    let dark = if transpose {
                        self.module(a, b)
                    } else {
                        self.module(b, a)
                    };
                    if dark == run_color {
                        run += 1;
                        if run == 5 {
                            result += 3;
                        } else if run > 5 {
                            result += 1;
                        }
                    } else {
                        self.add_history(run, &mut history);
                        if !run_color {
                            result += self.count_patterns(&history) * 40;
                        }
                        run_color = dark;
                        run = 1;
                    }
                }
                if run_color {
                    self.add_history(run, &mut history);
                    run = 0;
                }
                self.add_history(run + size, &mut history);
                result += self.count_patterns(&history) * 40;
            }
        }
        for y in 0..size - 1 {
            for x in 0..size - 1 {
                let color = self.module(x, y);
                if color == self.module(x + 1, y)
                    && color == self.module(x, y + 1)
                    && color == self.module(x + 1, y + 1)
                {
                    result += 3;
                }
            }
        }
        let dark = self.modules.iter().filter(|&&dark| dark).count() as i64;
        let total = (size * size) as i64;
        let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
        result + k as u32 * 10
    }

    fn add_history(&self, mut run: usize, history: &mut [usize; 7]) {
        if history[0] == 0 {
            run += self.size;
        }
        history.copy_within(0..6, 1);
        history[0] = run;
    }

    fn count_patterns(&self, history: &[usize; 7]) -> u32 {
        let n = history[1];
        let core =
            n > 0 && history[2] == n && history[3] == n * 3 && history[4] == n && history[5] == n;
        u32::from(core && history[0] >= n * 4 && history[6] >= n)
            + u32::from(core && history[6] >= n * 4 && history[0] >= n)
    }
}

/// `QRCodeSvg`: the code at `size` px square inside a white quiet zone `margin` modules wide.
pub fn qr_code(text: &str, size: f32, margin: usize) -> AnyElement {
    let Some(qr) = encode(text, Ecc::Medium) else {
        return div().size(px(size)).into_any_element();
    };
    let qr = std::rc::Rc::new(qr);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, white()));
            let module = bounds.size.width / (qr.size + margin * 2) as f32;
            for y in 0..qr.size {
                let mut x = 0;
                while x < qr.size {
                    if !qr.module(x, y) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < qr.size && qr.module(x, y) {
                        x += 1;
                    }
                    let origin = bounds.origin
                        + point(
                            module * (start + margin) as f32,
                            module * (y + margin) as f32,
                        );
                    let run = gpui_kit::size(module * (x - start) as f32, module);
                    window.paint_quad(fill(Bounds::new(origin, run), black()));
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Ecc, encode};

    /// Rows of the App Store link's code as `packages/shared/src/qrCode.ts` draws it.
    #[test]
    fn matches_the_web_encoder() {
        let qr = encode(
            "https://apps.apple.com/us/app/t3-code-remote-claude-more/id6787819824",
            Ecc::Medium,
        )
        .unwrap();
        let rows: Vec<String> = (0..qr.size)
            .map(|y| {
                (0..qr.size)
                    .map(|x| if qr.module(x, y) { '1' } else { '0' })
                    .collect()
            })
            .collect();
        assert_eq!(rows.len(), EXPECTED.len());
        for (row, expected) in rows.iter().zip(EXPECTED) {
            assert_eq!(row, expected);
        }
    }

    const EXPECTED: &[&str] = &[
        "1111111000111101001011111000101111111",
        "1000001001010100011100001001101000001",
        "1011101011001111000111101001001011101",
        "1011101011111010010100010110101011101",
        "1011101010111100001111010000101011101",
        "1000001010011101101010000011001000001",
        "1111111010101010101010101010101111111",
        "0000000010111011000011000001000000000",
        "1011111000100001001110000101001111100",
        "0101100111100111110000111110100000110",
        "0110101110000010010010100011101100011",
        "0100010101001110100001101000111100001",
        "0000111011000110010000110110111011111",
        "0000000011001010111101010000110100000",
        "0001001100100111110011100111110111001",
        "0010100100011101111101010001011110011",
        "0010111110011100100001010101011010111",
        "0010110001111011001011011010000101010",
        "1001101100101111100101000011101000111",
        "0101010001000101001111101011101100001",
        "0000011000000011010110101101011011100",
        "1100100010100100101100111000110001000",
        "1011101001110011101000100111010111011",
        "0010000011000011100010000010111110001",
        "0110101100011001001011110100011010111",
        "1010010101000101100001011110100100100",
        "1011101011010100000011001111001101011",
        "1010000101010110100001001000001100011",
        "1011001010010100011010111111111111111",
        "0000000011100010111111110101100011010",
        "1111111000111111010011000000101010111",
        "1000001010101000011111110001100011010",
        "1011101010010011100101010101111110110",
        "1011101010100001011011111010111011001",
        "1011101010001001100101000101010000011",
        "1000001000011011000111010010110010001",
        "1111111011001101110100001110010010111",
    ];
}
