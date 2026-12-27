// SPDX-License-Identifier: AGPL-3.0-only
//! Self-contained ISO/IEC 18004 Byte-Mode QR Code Encoder (ECC Level L, Versions 1..=20)
//! rendering crisp theme-adaptive SVG (`qr_svg`) and compact Unicode half-block terminal art.

const ALPHANUM_MAX_VER: usize = 20;

// (total_codewords, ec_per_block, g1_blocks, g1_data, g2_blocks, g2_data) for ECC Level L (versions 1..=20).
const ECC_L_TABLE: [(usize, usize, usize, usize, usize, usize); ALPHANUM_MAX_VER] = [
    (26, 7, 1, 19, 0, 0),       // v1
    (44, 10, 1, 34, 0, 0),      // v2
    (70, 15, 1, 55, 0, 0),      // v3
    (100, 20, 1, 80, 0, 0),     // v4
    (134, 26, 1, 108, 0, 0),    // v5
    (172, 18, 2, 68, 0, 0),     // v6
    (196, 20, 2, 78, 0, 0),     // v7
    (242, 24, 2, 97, 0, 0),     // v8
    (292, 30, 2, 116, 0, 0),    // v9
    (346, 18, 2, 68, 2, 69),    // v10
    (404, 20, 4, 81, 0, 0),     // v11
    (466, 24, 2, 92, 2, 93),    // v12
    (532, 26, 4, 107, 0, 0),    // v13
    (581, 30, 3, 115, 1, 116),  // v14
    (655, 22, 5, 87, 1, 88),    // v15
    (733, 24, 5, 98, 1, 99),    // v16
    (815, 28, 1, 107, 5, 108),  // v17
    (901, 30, 5, 120, 1, 121),  // v18
    (991, 28, 3, 113, 4, 114),  // v19
    (1085, 28, 3, 107, 5, 108), // v20
];

fn alignment_centers(version: usize) -> Vec<usize> {
    if version <= 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let size = version * 4 + 17;
    let step = if version == 32 {
        26
    } else {
        let raw = (size - 13) as f64 / (count - 1) as f64;
        ((raw / 2.0).ceil() as usize) * 2
    };
    let mut pos = vec![6usize];
    let mut cur = size - 7;
    for _ in 1..count {
        pos.push(cur);
        cur = cur.saturating_sub(step);
    }
    pos.sort_unstable();
    pos.dedup();
    pos
}

fn gf_mul(mut x: u8, mut y: u8) -> u8 {
    let mut z: u8 = 0;
    for _ in 0..8 {
        if (y & 1) != 0 {
            z ^= x;
        }
        let hi = (x & 0x80) != 0;
        x <<= 1;
        if hi {
            x ^= 0x1d;
        }
        y >>= 1;
    }
    z
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root: u8 = 1;
    for _ in 0..degree {
        for j in 0..degree {
            poly[j] = gf_mul(poly[j], root);
            if j + 1 < degree {
                poly[j] ^= poly[j + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], gen: &[u8]) -> Vec<u8> {
    let degree = gen.len();
    let mut rem = vec![0u8; degree];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[degree - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(gen.iter()) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }

    pub fn to_svg(&self) -> String {
        let quiet = 4usize;
        let total = self.size + quiet * 2;
        let mut path = String::with_capacity(self.size * self.size * 4);
        for y in 0..self.size {
            let mut x = 0;
            while x < self.size {
                if self.get(x, y) {
                    let start = x;
                    while x < self.size && self.get(x, y) {
                        x += 1;
                    }
                    let w = x - start;
                    path.push_str(&format!("M{} {}h{}v1h-{}z", start + quiet, y + quiet, w, w));
                } else {
                    x += 1;
                }
            }
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#ffffff"/><path fill="#000000" d="{path}"/></svg>"##
        )
    }

    pub fn to_terminal_unicode(&self) -> String {
        let quiet = 2usize;
        let total = self.size + quiet * 2;
        let at = |x: usize, y: usize| -> bool {
            if x < quiet || y < quiet || x >= quiet + self.size || y >= quiet + self.size {
                false
            } else {
                self.get(x - quiet, y - quiet)
            }
        };
        let mut out = String::new();
        let mut y = 0;
        while y < total {
            for x in 0..total {
                let top = at(x, y);
                let bot = if y + 1 < total { at(x, y + 1) } else { false };
                // Invert for dark terminal background readability (white quiet zone = █).
                let ch = match (!top, !bot) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                out.push(ch);
            }
            out.push('\n');
            y += 2;
        }
        out
    }
}

pub fn encode_qr_bytes(data: &[u8]) -> Result<QrMatrix, String> {
    let mut chosen_ver = 0usize;
    for (idx, &(_, _, g1b, g1d, g2b, g2d)) in ECC_L_TABLE.iter().enumerate() {
        let ver = idx + 1;
        let cap_bytes = g1b * g1d + g2b * g2d;
        let count_bits = if ver <= 9 { 8 } else { 16 };
        let needed_bits = 4 + count_bits + data.len() * 8;
        if needed_bits <= cap_bytes * 8 {
            chosen_ver = ver;
            break;
        }
    }
    if chosen_ver == 0 {
        return Err("QR payload exceeds version 20 ECC-L capacity".into());
    }

    let (_, ec_len, g1_blocks, g1_data, g2_blocks, g2_data) = ECC_L_TABLE[chosen_ver - 1];
    let total_data_bytes = g1_blocks * g1_data + g2_blocks * g2_data;

    // 1. Build bit stream: Byte mode (0100) + length + payload + terminator + pad bytes.
    let mut bits: Vec<bool> = Vec::with_capacity(total_data_bytes * 8);
    let push_bits = |bits: &mut Vec<bool>, val: u32, count: usize| {
        for i in (0..count).rev() {
            bits.push(((val >> i) & 1) != 0);
        }
    };
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len() as u32, if chosen_ver <= 9 { 8 } else { 16 });
    for &b in data {
        push_bits(&mut bits, u32::from(b), 8);
    }
    let cap_bits = total_data_bytes * 8;
    let term = (cap_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(total_data_bytes);
    for chunk in bits.chunks(8) {
        let mut v = 0u8;
        for &bit in chunk {
            v = (v << 1) | u8::from(bit);
        }
        codewords.push(v);
    }
    let mut pad_toggle = true;
    while codewords.len() < total_data_bytes {
        codewords.push(if pad_toggle { 0xEC } else { 0x11 });
        pad_toggle = !pad_toggle;
    }

    // 2. Split into RS blocks and interleave data + ECC codewords.
    let gen = rs_generator(ec_len);
    let mut data_blocks: Vec<Vec<u8>> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut ecc_blocks: Vec<Vec<u8>> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut cursor = 0usize;
    for _ in 0..g1_blocks {
        let blk = codewords[cursor..cursor + g1_data].to_vec();
        ecc_blocks.push(rs_remainder(&blk, &gen));
        data_blocks.push(blk);
        cursor += g1_data;
    }
    for _ in 0..g2_blocks {
        let blk = codewords[cursor..cursor + g2_data].to_vec();
        ecc_blocks.push(rs_remainder(&blk, &gen));
        data_blocks.push(blk);
        cursor += g2_data;
    }
    let max_data = g1_data.max(g2_data);
    let mut final_bytes = Vec::with_capacity(total_data_bytes + (g1_blocks + g2_blocks) * ec_len);
    for i in 0..max_data {
        for blk in &data_blocks {
            if i < blk.len() {
                final_bytes.push(blk[i]);
            }
        }
    }
    for i in 0..ec_len {
        for blk in &ecc_blocks {
            final_bytes.push(blk[i]);
        }
    }

    // 3. Draw function patterns.
    let size = chosen_ver * 4 + 17;
    let mut modules = vec![false; size * size];
    let mut is_func = vec![false; size * size];
    let set_fn = |modules: &mut [bool], is_func: &mut [bool], x: usize, y: usize, dark: bool| {
        modules[y * size + x] = dark;
        is_func[y * size + x] = true;
    };

    // Timing patterns
    for i in 0..size {
        set_fn(&mut modules, &mut is_func, 6, i, i % 2 == 0);
        set_fn(&mut modules, &mut is_func, i, 6, i % 2 == 0);
    }

    // Finder patterns + separators
    for &(fx, fy) in &[(3isize, 3isize), (size as isize - 4, 3), (3, size as isize - 4)] {
        for dy in -4..=4isize {
            for dx in -4..=4isize {
                let x = fx + dx;
                let y = fy + dy;
                if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
                    let dist = dx.abs().max(dy.abs());
                    let dark = dist != 2 && dist != 4;
                    set_fn(&mut modules, &mut is_func, x as usize, y as usize, dark);
                }
            }
        }
    }

    // Alignment patterns
    let centers = alignment_centers(chosen_ver);
    for &cy in &centers {
        for &cx in &centers {
            if (cx == 6 && cy == 6) || (cx == 6 && cy == size - 7) || (cx == size - 7 && cy == 6) {
                continue;
            }
            for dy in -2..=2isize {
                for dx in -2..=2isize {
                    let dist = dx.abs().max(dy.abs());
                    set_fn(
                        &mut modules,
                        &mut is_func,
                        (cx as isize + dx) as usize,
                        (cy as isize + dy) as usize,
                        dist != 1,
                    );
                }
            }
        }
    }

    // Reserve format info areas + dark module
    for i in 0..=8 {
        if i != 6 {
            set_fn(&mut modules, &mut is_func, 8, i, false);
            set_fn(&mut modules, &mut is_func, i, 8, false);
        }
    }
    for i in 0..8 {
        set_fn(&mut modules, &mut is_func, size - 1 - i, 8, false);
        set_fn(&mut modules, &mut is_func, 8, size - 1 - i, false);
    }
    set_fn(&mut modules, &mut is_func, 8, size - 8, true);

    // Version info for v >= 7
    if chosen_ver >= 7 {
        let mut rem = chosen_ver as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let vbits = ((chosen_ver as u32) << 12) | rem;
        for i in 0..18 {
            let bit = ((vbits >> i) & 1) != 0;
            let a = size - 11 + i % 3;
            let b = i / 3;
            set_fn(&mut modules, &mut is_func, a, b, bit);
            set_fn(&mut modules, &mut is_func, b, a, bit);
        }
    }

    // 4. Place data bits in zigzag columns.
    let mut bit_idx = 0usize;
    let total_bits = final_bytes.len() * 8;
    let mut right = (size - 1) as isize;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2isize {
                let x = (right - dx) as usize;
                if !is_func[y * size + x] {
                    let dark = if bit_idx < total_bits {
                        ((final_bytes[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1) != 0
                    } else {
                        false
                    };
                    modules[y * size + x] = dark;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        right -= 2;
    }

    // 5. Apply Mask 0 ((x + y) % 2 == 0) and write ECC-L (01) + Mask 0 (000) format bits.
    let mask_id: u32 = 0;
    for y in 0..size {
        for x in 0..size {
            if !is_func[y * size + x] && (x + y).is_multiple_of(2) {
                modules[y * size + x] = !modules[y * size + x];
            }
        }
    }
    let fmt_data: u32 = (0b01 << 3) | mask_id;
    let mut fmt_rem = fmt_data;
    for _ in 0..10 {
        fmt_rem = (fmt_rem << 1) ^ ((fmt_rem >> 9) * 0x537);
    }
    let fmt_bits = ((fmt_data << 10) | fmt_rem) ^ 0x5412;
    for i in 0..6 {
        modules[i * size + 8] = ((fmt_bits >> i) & 1) != 0;
    }
    modules[7 * size + 8] = ((fmt_bits >> 6) & 1) != 0;
    modules[8 * size + 8] = ((fmt_bits >> 7) & 1) != 0;
    modules[8 * size + 7] = ((fmt_bits >> 8) & 1) != 0;
    for i in 9..15 {
        modules[8 * size + (14 - i)] = ((fmt_bits >> i) & 1) != 0;
    }
    for i in 0..8 {
        modules[8 * size + (size - 1 - i)] = ((fmt_bits >> i) & 1) != 0;
    }
    for i in 8..15 {
        modules[(size - 15 + i) * size + 8] = ((fmt_bits >> i) & 1) != 0;
    }

    Ok(QrMatrix { size, modules })
}
