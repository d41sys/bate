//! Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, EC level M, versions 1–10).
//! Used to render pairing QR codes in both `native` (via SVG) and `window/ui` (via rows) with zero
//! external dependencies.

/// A QR Code matrix (`size` x `size`, `true` = dark module).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qr {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl Qr {
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    /// Compact row strings (`'1'` = dark, `'0'` = light) for JSON transport to the web UI.
    pub fn rows(&self) -> Vec<String> {
        (0..self.size)
            .map(|y| {
                (0..self.size)
                    .map(|x| if self.get(x, y) { '1' } else { '0' })
                    .collect()
            })
            .collect()
    }

    /// Self-contained monochrome SVG with a 4-module quiet zone (`fill="#000"`).
    pub fn to_svg(&self) -> String {
        let quiet = 4usize;
        let dim = self.size + quiet * 2;
        let mut d = String::new();
        for y in 0..self.size {
            let mut x = 0;
            while x < self.size {
                if !self.get(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < self.size && self.get(x, y) {
                    x += 1;
                }
                let w = x - start;
                use std::fmt::Write;
                let _ = write!(d, "M{},{}h{}v1h-{}z", start + quiet, y + quiet, w, w);
            }
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {dim} {dim}\" shape-rendering=\"crispEdges\">\
             <path fill=\"#000\" d=\"{d}\"/></svg>"
        )
    }
}

/// Parameters for QR versions 1..=10 at Error Correction Level M (ISO/IEC 18004 Table 9).
struct VersionSpec {
    version: usize,
    total_data: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

const VERSIONS: [VersionSpec; 10] = [
    VersionSpec {
        version: 1,
        total_data: 16,
        ec_per_block: 10,
        g1_blocks: 1,
        g1_data: 16,
        g2_blocks: 0,
        g2_data: 0,
        align: &[],
    },
    VersionSpec {
        version: 2,
        total_data: 28,
        ec_per_block: 16,
        g1_blocks: 1,
        g1_data: 28,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 18],
    },
    VersionSpec {
        version: 3,
        total_data: 44,
        ec_per_block: 26,
        g1_blocks: 1,
        g1_data: 44,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22],
    },
    VersionSpec {
        version: 4,
        total_data: 64,
        ec_per_block: 18,
        g1_blocks: 2,
        g1_data: 32,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 26],
    },
    VersionSpec {
        version: 5,
        total_data: 86,
        ec_per_block: 24,
        g1_blocks: 2,
        g1_data: 43,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 30],
    },
    VersionSpec {
        version: 6,
        total_data: 108,
        ec_per_block: 16,
        g1_blocks: 4,
        g1_data: 27,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 34],
    },
    VersionSpec {
        version: 7,
        total_data: 124,
        ec_per_block: 18,
        g1_blocks: 4,
        g1_data: 31,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22, 38],
    },
    VersionSpec {
        version: 8,
        total_data: 154,
        ec_per_block: 22,
        g1_blocks: 2,
        g1_data: 38,
        g2_blocks: 2,
        g2_data: 39,
        align: &[6, 24, 42],
    },
    VersionSpec {
        version: 9,
        total_data: 182,
        ec_per_block: 22,
        g1_blocks: 3,
        g1_data: 36,
        g2_blocks: 2,
        g2_data: 37,
        align: &[6, 26, 46],
    },
    VersionSpec {
        version: 10,
        total_data: 216,
        ec_per_block: 26,
        g1_blocks: 4,
        g1_data: 43,
        g2_blocks: 1,
        g2_data: 44,
        align: &[6, 28, 50],
    },
];

/// Encodes UTF-8 `text` into a QR Code (Byte mode, EC level M). Returns `None` if `text` is
/// empty or exceeds version 10 capacity (213 bytes).
pub fn encode(text: &str) -> Option<Qr> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let spec = VERSIONS.iter().find(|v| {
        let count_bits = if v.version <= 9 { 8 } else { 16 };
        let needed_bits = 4 + count_bits + bytes.len() * 8;
        needed_bits <= v.total_data * 8
    })?;

    let codewords = make_codewords(bytes, spec);
    let size = spec.version * 4 + 17;
    let mut base = vec![false; size * size];
    let mut func = vec![false; size * size];

    place_functions(spec, size, &mut base, &mut func);
    place_data(size, &codewords, &mut base, &func);

    let mut best_mask = 0u8;
    let mut best_penalty = u32::MAX;
    let mut best_modules = Vec::new();
    for mask in 0..8u8 {
        let mut candidate = base.clone();
        apply_mask(size, mask, &mut candidate, &func);
        write_format(size, mask, &mut candidate);
        if spec.version >= 7 {
            write_version(spec.version, size, &mut candidate);
        }
        let p = penalty(size, &candidate);
        if p < best_penalty {
            best_penalty = p;
            best_mask = mask;
            best_modules = candidate;
        }
    }
    let _ = best_mask;
    Some(Qr {
        size,
        modules: best_modules,
    })
}

fn push_bits(bits: &mut Vec<bool>, val: u32, len: usize) {
    for i in (0..len).rev() {
        bits.push(((val >> i) & 1) != 0);
    }
}

fn make_codewords(bytes: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut bits = Vec::with_capacity(spec.total_data * 8);
    // Byte mode indicator (0100) + character count indicator.
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, bytes.len() as u32, count_bits);
    for &b in bytes {
        push_bits(&mut bits, u32::from(b), 8);
    }
    let cap = spec.total_data * 8;
    let term = (cap - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut data = Vec::with_capacity(spec.total_data);
    for chunk in bits.chunks(8) {
        let byte = chunk
            .iter()
            .fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit));
        data.push(byte);
    }
    let pads = [0xECu8, 0x11u8];
    let mut pad_i = 0;
    while data.len() < spec.total_data {
        data.push(pads[pad_i % 2]);
        pad_i += 1;
    }

    // Split into RS blocks and compute EC codewords.
    let poly = rs_generator(spec.ec_per_block);
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut offset = 0;
    for (count, len) in [
        (spec.g1_blocks, spec.g1_data),
        (spec.g2_blocks, spec.g2_data),
    ] {
        for _ in 0..count {
            let block = &data[offset..offset + len];
            offset += len;
            ec_blocks.push(rs_remainder(block, &poly));
            data_blocks.push(block);
        }
    }

    // Interleave data codewords, then EC codewords.
    let max_data = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(spec.total_data + ec_blocks.len() * spec.ec_per_block);
    for i in 0..max_data {
        for block in &data_blocks {
            if i < block.len() {
                out.push(block[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            out.push(ec[i]);
        }
    }
    out
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    // Leading coefficient is always 1; drop it for synthetic division.
    poly.remove(0);
    poly
}

fn rs_remainder(data: &[u8], poly: &[u8]) -> Vec<u8> {
    let mut rem = vec![0u8; poly.len()];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[poly.len() - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(poly.iter()) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn set_func(size: usize, x: usize, y: usize, dark: bool, mods: &mut [bool], func: &mut [bool]) {
    mods[y * size + x] = dark;
    func[y * size + x] = true;
}

fn place_finder(size: usize, cx: isize, cy: isize, mods: &mut [bool], func: &mut [bool]) {
    for dy in -4..=4isize {
        for dx in -4..=4isize {
            let (x, y) = (cx + dx, cy + dy);
            if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                let dist = dx.abs().max(dy.abs());
                let dark = dist != 2 && dist != 4;
                set_func(size, x as usize, y as usize, dark, mods, func);
            }
        }
    }
}

fn place_alignment(size: usize, cx: usize, cy: usize, mods: &mut [bool], func: &mut [bool]) {
    for dy in -2..=2isize {
        for dx in -2..=2isize {
            let dist = dx.abs().max(dy.abs());
            let dark = dist != 1;
            set_func(
                size,
                (cx as isize + dx) as usize,
                (cy as isize + dy) as usize,
                dark,
                mods,
                func,
            );
        }
    }
}

fn place_functions(spec: &VersionSpec, size: usize, mods: &mut [bool], func: &mut [bool]) {
    // Timing patterns.
    for i in 0..size {
        set_func(size, 6, i, i % 2 == 0, mods, func);
        set_func(size, i, 6, i % 2 == 0, mods, func);
    }
    // Three finder patterns + separators.
    let s = size as isize;
    place_finder(size, 3, 3, mods, func);
    place_finder(size, s - 4, 3, mods, func);
    place_finder(size, 3, s - 4, mods, func);

    // Alignment patterns.
    let coords = spec.align;
    let last = coords.len().saturating_sub(1);
    for (i, &cy) in coords.iter().enumerate() {
        for (j, &cx) in coords.iter().enumerate() {
            let skip = (i == 0 && (j == 0 || j == last)) || (i == last && j == 0);
            if !skip {
                place_alignment(size, cx, cy, mods, func);
            }
        }
    }

    // Reserve format info strips (filled after masking).
    for i in 0..=8 {
        if i != 6 {
            set_func(size, 8, i, false, mods, func);
            set_func(size, i, 8, false, mods, func);
        }
    }
    for i in 0..8 {
        set_func(size, size - 1 - i, 8, false, mods, func);
        set_func(size, 8, size - 1 - i, false, mods, func);
    }
    // Dark module.
    set_func(size, 8, size - 8, true, mods, func);

    // Reserve version info blocks for versions >= 7.
    if spec.version >= 7 {
        for i in 0..6 {
            for j in 0..3 {
                set_func(size, size - 11 + j, i, false, mods, func);
                set_func(size, i, size - 11 + j, false, mods, func);
            }
        }
    }
}

fn place_data(size: usize, codewords: &[u8], mods: &mut [bool], func: &[bool]) {
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut right = (size - 1) as isize;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for vert in 0..size {
            let y = if upward { size - 1 - vert } else { vert };
            for j in 0..2 {
                let x = (right - j) as usize;
                if !func[y * size + x] {
                    let dark = if bit_idx < total_bits {
                        ((codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    mods[y * size + x] = dark;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }
}

fn apply_mask(size: usize, mask: u8, mods: &mut [bool], func: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            if func[y * size + x] {
                continue;
            }
            let flip = match mask {
                0 => (x + y).is_multiple_of(2),
                1 => y.is_multiple_of(2),
                2 => x.is_multiple_of(3),
                3 => (x + y).is_multiple_of(3),
                4 => (y / 2 + x / 3).is_multiple_of(2),
                5 => (x * y) % 2 + (x * y) % 3 == 0,
                6 => ((x * y) % 2 + (x * y) % 3).is_multiple_of(2),
                _ => ((x + y) % 2 + (x * y) % 3).is_multiple_of(2),
            };
            if flip {
                mods[y * size + x] = !mods[y * size + x];
            }
        }
    }
}

fn write_format(size: usize, mask: u8, mods: &mut [bool]) {
    // EC Level M = 00 in format bits (L=01, M=00, Q=11, H=10).
    let data = u32::from(mask & 7);
    let mut rem = data << 10;
    for i in (0..5).rev() {
        if ((rem >> (i + 10)) & 1) != 0 {
            rem ^= 0x537 << i;
        }
    }
    let bits = ((data << 10) | rem) ^ 0x5412;

    // First copy around top-left finder.
    for i in 0..6 {
        mods[i * size + 8] = ((bits >> i) & 1) != 0;
    }
    mods[7 * size + 8] = ((bits >> 6) & 1) != 0;
    mods[8 * size + 8] = ((bits >> 7) & 1) != 0;
    mods[8 * size + 7] = ((bits >> 8) & 1) != 0;
    for i in 9..15 {
        mods[8 * size + (14 - i)] = ((bits >> i) & 1) != 0;
    }
    // Second copy split between top-right and bottom-left finders.
    for i in 0..8 {
        mods[8 * size + (size - 1 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 8..15 {
        mods[(size - 15 + i) * size + 8] = ((bits >> i) & 1) != 0;
    }
    mods[(size - 8) * size + 8] = true;
}

fn write_version(version: usize, size: usize, mods: &mut [bool]) {
    let mut rem = (version as u32) << 12;
    for i in (0..6).rev() {
        if ((rem >> (i + 12)) & 1) != 0 {
            rem ^= 0x1F25 << i;
        }
    }
    let bits = ((version as u32) << 12) | rem;
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        mods[b * size + a] = dark;
        mods[a * size + b] = dark;
    }
}

fn penalty(size: usize, mods: &[bool]) -> u32 {
    let mut score = 0u32;
    // Rule 1: 5+ same-color modules in a row or column.
    for y in 0..size {
        let (mut run_color, mut run_len) = (false, 0u32);
        for x in 0..size {
            let c = mods[y * size + x];
            if c == run_color {
                run_len += 1;
                if run_len == 5 {
                    score += 3;
                } else if run_len > 5 {
                    score += 1;
                }
            } else {
                run_color = c;
                run_len = 1;
            }
        }
    }
    for x in 0..size {
        let (mut run_color, mut run_len) = (false, 0u32);
        for y in 0..size {
            let c = mods[y * size + x];
            if c == run_color {
                run_len += 1;
                if run_len == 5 {
                    score += 3;
                } else if run_len > 5 {
                    score += 1;
                }
            } else {
                run_color = c;
                run_len = 1;
            }
        }
    }
    // Rule 2: 2x2 blocks of same color.
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = mods[y * size + x];
            if c == mods[y * size + x + 1]
                && c == mods[(y + 1) * size + x]
                && c == mods[(y + 1) * size + x + 1]
            {
                score += 3;
            }
        }
    }
    // Rule 4: balance of dark modules.
    let dark = mods.iter().filter(|&&m| m).count();
    let total = size * size;
    let k = (dark * 20).abs_diff(total * 10) / total;
    score + (k as u32) * 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_pairing_urls_deterministically_with_valid_finders_and_svg() {
        let url = "https://192.168.1.42:47822/?pair=739204";
        let qr = encode(url).expect("fits in version 3");
        assert_eq!(qr, encode(url).unwrap(), "deterministic");
        assert!(qr.size >= 21 && (qr.size - 17).is_multiple_of(4));
        // Top-left 7x7 finder corners and 3x3 center are dark, ring around center is light.
        assert!(qr.get(0, 0) && qr.get(6, 0) && qr.get(0, 6) && qr.get(6, 6));
        assert!(qr.get(3, 3));
        assert!(!qr.get(1, 1) && !qr.get(5, 5));
        // Timing pattern on row 6 alternates dark/light.
        assert!(qr.get(8, 6) && !qr.get(9, 6) && qr.get(10, 6));
        // Dark module is always set.
        assert!(qr.get(8, qr.size - 8));

        let rows = qr.rows();
        assert_eq!(rows.len(), qr.size);
        assert!(rows.iter().all(|r| r.len() == qr.size));
        let svg = qr.to_svg();
        let dim = qr.size + 8;
        assert!(svg.contains(&format!("viewBox=\"0 0 {dim} {dim}\"")));
        assert!(svg.contains("<path fill=\"#000\" d=\"M"));

        // Version 7+ (long URL with version info) encodes cleanly; >213 bytes returns None.
        let long = format!(
            "https://{}.tailnet.ts.net:47822/?pair=123456",
            "a".repeat(120)
        );
        let big = encode(&long).expect("version 8..10");
        assert!(big.size >= 45);
        assert!(encode("").is_none());
        assert!(encode(&"x".repeat(300)).is_none());
    }
}
