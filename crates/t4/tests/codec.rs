use mecofax_t4::{
    Bitmap, Compression, DecodeOptions, EncodeOptions, Resolution, decode, decode_with, encode,
    reverse_bits,
};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

const ALL: [Compression; 3] = [Compression::MH, Compression::MR, Compression::MMR];

fn opts(c: Compression) -> EncodeOptions {
    EncodeOptions {
        compression: c,
        min_bits_per_row: 0,
        end_of_page: true,
    }
}

/// Transmission-order bit string of LSB-first packed data.
fn bit_string(data: &[u8]) -> String {
    data.iter()
        .flat_map(|b| (0..8).map(move |i| if b >> i & 1 == 1 { '1' } else { '0' }))
        .collect()
}

fn random_page(rng: &mut StdRng, width: u32, height: u32, density: f64) -> Bitmap {
    let mut b = Bitmap::new(width, height, Resolution::Fine);
    for y in 0..height {
        for x in 0..width {
            if rng.random_bool(density) {
                b.set(x, y, true);
            }
        }
    }
    b
}

/// Something that looks like a printed text page: lines of "words" made of glyph-like
/// blobs, a few rules and a filled box.
fn text_page(rng: &mut StdRng, width: u32, height: u32, res: Resolution) -> Bitmap {
    let mut b = Bitmap::new(width, height, res);
    let line_h = 28.min(height.max(1));
    let mut y = 40.min(height);
    while y + line_h < height.saturating_sub(40) {
        let mut x = 80.min(width);
        while x + 40 < width.saturating_sub(80) {
            let word = rng.random_range(2..10);
            for _ in 0..word {
                let gw = rng.random_range(8..16);
                // glyph: a few strokes
                for _ in 0..rng.random_range(2..5) {
                    let sx = x + rng.random_range(0..gw);
                    let sy = y + rng.random_range(0..line_h / 2);
                    let (w, h) = if rng.random_bool(0.5) {
                        (rng.random_range(2..4), rng.random_range(6..line_h - 4))
                    } else {
                        (rng.random_range(4..gw), rng.random_range(2..4))
                    };
                    for yy in sy..(sy + h).min(height) {
                        for xx in sx..(sx + w).min(width) {
                            b.set(xx, yy, true);
                        }
                    }
                }
                x += gw + 3;
            }
            x += rng.random_range(10..20);
        }
        y += line_h + rng.random_range(8..20);
    }
    if height > 200 && width > 400 {
        for x in 100..width - 100 {
            b.set(x, 150, true);
            b.set(x, 151, true);
        }
        for yy in 160..200 {
            for xx in width / 2..width / 2 + 150 {
                b.set(xx, yy, true);
            }
        }
    }
    b
}

fn assert_round_trip(page: &Bitmap, c: Compression) {
    let data = encode(page, &opts(c));
    let res = decode(&data, c, page.width, page.resolution).expect("decode");
    assert_eq!(res.bad_rows, 0, "{c:?} width {}", page.width);
    assert_eq!(res.bitmap.height, page.height, "{c:?} width {}", page.width);
    if res.bitmap != *page {
        for y in 0..page.height {
            if res.bitmap.row(y) != page.row(y) {
                panic!("{c:?} width {}: row {y} differs", page.width);
            }
        }
    }
    assert_eq!(&res.bitmap, page);
    cross_check_hayro(page, &data, c);
}

/// Decode with an independent decoder (hayro-ccitt, MSB-first).
fn cross_check_hayro(page: &Bitmap, data: &[u8], c: Compression) {
    struct Sink {
        width: u32,
        rows: Vec<Vec<bool>>,
    }
    impl hayro_ccitt::Decoder for Sink {
        fn push_row(&mut self, changes: &[u32]) {
            let mut row = vec![false; self.width as usize];
            let mut i = 0;
            while i < changes.len() {
                let s = changes[i] as usize;
                let e = changes
                    .get(i + 1)
                    .map(|&e| e as usize)
                    .unwrap_or(self.width as usize);
                for p in row.iter_mut().take(e).skip(s) {
                    *p = true;
                }
                i += 2;
            }
            self.rows.push(row);
        }
    }
    let mut msb = data.to_vec();
    reverse_bits(&mut msb);
    let settings = hayro_ccitt::DecodeSettings {
        columns: page.width,
        rows: page.height,
        end_of_block: true,
        end_of_line: c != Compression::MMR,
        rows_are_byte_aligned: false,
        encoding: match c {
            Compression::MH => hayro_ccitt::EncodingMode::Group3_1D,
            Compression::MR => hayro_ccitt::EncodingMode::Group3_2D,
            Compression::MMR => hayro_ccitt::EncodingMode::Group4,
        },
        strict: false,
    };
    let mut ctx = hayro_ccitt::DecoderContext::new(settings);
    let mut sink = Sink {
        width: page.width,
        rows: Vec::new(),
    };
    let _ = hayro_ccitt::decode(&msb, &mut sink, &mut ctx);
    assert_eq!(
        sink.rows.len() as u32,
        page.height,
        "hayro-ccitt row count for {c:?}"
    );
    for (y, row) in sink.rows.iter().enumerate() {
        for (x, &p) in row.iter().enumerate() {
            assert_eq!(
                p,
                page.get(x as u32, y as u32),
                "hayro-ccitt {c:?} pixel {x},{y}"
            );
        }
    }
}

#[test]
fn known_answer_mh_white_and_black_rows() {
    let mut page = Bitmap::new(1728, 2, Resolution::Standard);
    for x in 0..1728 {
        page.set(x, 1, true);
    }
    let data = encode(&page, &opts(Compression::MH));
    let bits = bit_string(&data);
    let eol = "000000000001";
    let expected = format!(
        "{eol}{}{}{eol}{}{}{}{}{}",
        "010011011",     // white make-up 1728
        "00110101",      // white terminating 0
        "00110101",      // white 0 (row starts black)
        "0000001100101", // black make-up 1728
        "0000110111",    // black terminating 0
        eol.repeat(6),   // RTC
        ""
    );
    assert!(bits.starts_with(&expected), "\n{bits}\n{expected}");
    assert!(bits[expected.len()..].chars().all(|c| c == '0'));
}

#[test]
fn known_answer_mh_short_runs() {
    // Row: 2 white, 3 black, 1 white, rest (width 10 -> 4) black.
    let mut page = Bitmap::new(10, 1, Resolution::Fine);
    for x in [2, 3, 4, 6, 7, 8, 9] {
        page.set(x, 0, true);
    }
    let data = encode(
        &page,
        &EncodeOptions {
            compression: Compression::MH,
            min_bits_per_row: 0,
            end_of_page: false,
        },
    );
    let bits = bit_string(&data);
    // EOL, W2=0111, B3=10, W1=000111, B4=011, EOL
    let expected = "000000000001".to_string() + "0111" + "10" + "000111" + "011" + "000000000001";
    assert!(bits.starts_with(&expected), "{bits}");
}

#[test]
fn known_answer_mr_and_mmr_modes() {
    // Two identical rows: second row codes as vertical modes only.
    let mut page = Bitmap::new(16, 2, Resolution::Standard);
    for y in 0..2 {
        for x in 4..8 {
            page.set(x, y, true);
        }
    }
    let data = encode(&page, &opts(Compression::MR));
    let bits = bit_string(&data);
    // EOL+1, W4=1011, B4=011, W8=10011, EOL+0, V0 V0 V0 (a1=4, a2=8, end at 16)
    let expected = "0000000000011".to_string() + "1011" + "011" + "10011" + "0000000000010" + "111";
    assert!(bits.starts_with(&expected), "{bits}");

    let data = encode(&page, &opts(Compression::MMR));
    let bits = bit_string(&data);
    // Row 1 vs white reference: H W4 B4 (001 1011 011), then V0 for the end (b1 = 16).
    // Row 2: V0 V0 V0. Then EOFB.
    let expected = "001".to_string() + "1011" + "011" + "1" + "111" + "000000000001000000000001";
    assert!(bits.starts_with(&expected), "{bits}");
}

#[test]
fn known_answer_pass_mode() {
    // Reference: black 2..4; coding row: all white -> pass mode then V0.
    let mut page = Bitmap::new(8, 2, Resolution::Fine);
    page.set(2, 0, true);
    page.set(3, 0, true);
    let data = encode(&page, &opts(Compression::MMR));
    let bits = bit_string(&data);
    // Row 1: b1 = 8 (white ref) -> a1=2: H W2 B2 (001 0111 11), then a0 = 4, b1 = 8, a1 = 8 -> V0.
    // Row 2: b1=2, b2=4 < a1=8 -> P (0001); a0=4, b1=8 -> V0.
    let expected = "001".to_string() + "0111" + "11" + "1" + "0001" + "1";
    assert!(bits.starts_with(&expected), "{bits}");
    assert_round_trip(&page, Compression::MMR);
}

#[test]
fn round_trip_uniform_pages() {
    for &w in &[
        1728u32, 2048, 2432, 1, 7, 8, 9, 63, 64, 65, 1727, 1729, 3456,
    ] {
        for black in [false, true] {
            let mut page = Bitmap::new(w, 5, Resolution::Fine);
            if black {
                page.data.fill(0xFF);
                // Clear padding bits beyond the width (they are not part of the image).
                for y in 0..5 {
                    let row = page.row_mut(y);
                    if w % 8 != 0 {
                        *row.last_mut().unwrap() &= 0xFF << (8 - w % 8);
                    }
                }
            }
            for c in ALL {
                assert_round_trip(&page, c);
            }
        }
    }
}

#[test]
fn round_trip_random_pages() {
    let mut rng = StdRng::seed_from_u64(1);
    for &w in &[1728u32, 2048, 2432, 13, 100, 1001, 1733] {
        for density in [0.01, 0.1, 0.5, 0.9] {
            let page = random_page(&mut rng, w, 24, density);
            for c in ALL {
                assert_round_trip(&page, c);
            }
        }
    }
}

#[test]
fn round_trip_long_runs() {
    // Runs > 2560 need repeated extended make-up codes.
    for w in [2560u32, 2561, 2623, 2624, 5000, 6000] {
        let mut page = Bitmap::new(w, 3, Resolution::Fine);
        for x in 10..w - 3 {
            page.set(x, 1, true);
        }
        for c in ALL {
            assert_round_trip(&page, c);
        }
    }
}

#[test]
fn round_trip_alternating_pixels() {
    for &w in &[1728u32, 2048, 2432, 17] {
        let mut checker = Bitmap::new(w, 16, Resolution::Fine);
        let mut stripes = Bitmap::new(w, 16, Resolution::Fine);
        for y in 0..16 {
            for x in 0..w {
                checker.set(x, y, (x + y) % 2 == 0);
                stripes.set(x, y, x % 2 == 1);
            }
        }
        for c in ALL {
            assert_round_trip(&checker, c);
            assert_round_trip(&stripes, c);
        }
    }
}

#[test]
fn round_trip_text_pages_all_resolutions() {
    let mut rng = StdRng::seed_from_u64(7);
    for (res, h) in [
        (Resolution::Standard, 1143),
        (Resolution::Fine, 2287),
        (Resolution::SuperFine, 4573),
    ] {
        let page = text_page(&mut rng, 1728, h, res);
        for c in ALL {
            assert_round_trip(&page, c);
        }
    }
    for w in [2048, 2432, 1500] {
        let page = text_page(&mut rng, w, 600, Resolution::Fine);
        for c in ALL {
            assert_round_trip(&page, c);
        }
    }
}

#[test]
fn mr_uses_k_factor() {
    let mut rng = StdRng::seed_from_u64(3);
    for (res, k) in [
        (Resolution::Standard, 2),
        (Resolution::Fine, 4),
        (Resolution::SuperFine, 4),
    ] {
        let page = text_page(&mut rng, 1728, 40, res);
        let data = encode(&page, &opts(Compression::MR));
        let bits = bit_string(&data);
        // Collect tag bits following each EOL.
        let mut tags = Vec::new();
        let mut zeros = 0;
        let b = bits.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'0' {
                zeros += 1;
            } else {
                if zeros >= 11 && i + 1 < b.len() {
                    tags.push(b[i + 1] == b'1');
                    i += 1;
                }
                zeros = 0;
            }
            i += 1;
        }
        // 40 rows + 6 RTC EOLs.
        assert_eq!(tags.len(), 46);
        for (row, &tag) in tags.iter().take(40).enumerate() {
            assert_eq!(tag, row % k == 0, "row {row}");
        }
        assert!(tags[40..].iter().all(|&t| t));
    }
}

/// Bit lengths of each coded line (from the end of one EOL to the end of the next one).
fn line_lengths(bits: &str, two_d: bool) -> Vec<usize> {
    let b = bits.as_bytes();
    let mut ends = Vec::new();
    let mut zeros = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'0' {
            zeros += 1;
        } else {
            if zeros >= 11 {
                if two_d {
                    i += 1;
                }
                ends.push(i + 1);
            }
            zeros = 0;
        }
        i += 1;
    }
    ends.windows(2).map(|w| w[1] - w[0]).collect()
}

#[test]
fn min_bits_per_row_fill() {
    let mut rng = StdRng::seed_from_u64(11);
    let page = text_page(&mut rng, 1728, 300, Resolution::Fine);
    for c in [Compression::MH, Compression::MR] {
        for min in [0u32, 100, 480, 1200, 2400] {
            let data = encode(
                &page,
                &EncodeOptions {
                    compression: c,
                    min_bits_per_row: min,
                    end_of_page: true,
                },
            );
            let lens = line_lengths(&bit_string(&data), c == Compression::MR);
            // 300 rows (each terminated by an EOL) + 5 more EOLs of the RTC.
            assert_eq!(lens.len(), 300 + 5);
            for &l in &lens[..300] {
                assert!(l >= min as usize, "{c:?} min {min}: line has {l} bits");
            }
            if min >= 1200 {
                // Mostly white rows are padded to exactly the minimum.
                assert!(lens[..300].iter().filter(|&&l| l == min as usize).count() > 100);
            }
            let res = decode(&data, c, 1728, Resolution::Fine).unwrap();
            assert_eq!(res.bitmap, page);
            assert_eq!(res.bad_rows, 0);
        }
    }
}

#[test]
fn without_end_of_page() {
    let mut rng = StdRng::seed_from_u64(5);
    let page = text_page(&mut rng, 1728, 100, Resolution::Fine);
    for c in ALL {
        let data = encode(
            &page,
            &EncodeOptions {
                compression: c,
                min_bits_per_row: 0,
                end_of_page: false,
            },
        );
        let res = decode(&data, c, 1728, Resolution::Fine).unwrap();
        assert_eq!(res.bitmap, page, "{c:?}");
        assert_eq!(res.bad_rows, 0);
    }
}

/// Shift a bit stream: drop the first `n` bits (LSB-first packing).
fn drop_bits(data: &[u8], n: usize) -> Vec<u8> {
    let bits: Vec<bool> = data
        .iter()
        .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1))
        .skip(n)
        .collect();
    bits.chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |acc, (i, &b)| acc | ((b as u8) << i))
        })
        .collect()
}

/// Prepend bits (given as a '0'/'1' string) to a stream.
fn prepend_bits(prefix: &str, data: &[u8]) -> Vec<u8> {
    let mut bits: Vec<bool> = prefix.chars().map(|c| c == '1').collect();
    bits.extend(
        data.iter()
            .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1)),
    );
    bits.chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |acc, (i, &b)| acc | ((b as u8) << i))
        })
        .collect()
}

#[test]
fn missing_initial_eol_and_leading_fill() {
    let mut rng = StdRng::seed_from_u64(9);
    let page = text_page(&mut rng, 1728, 120, Resolution::Fine);
    for c in [Compression::MH, Compression::MR] {
        let data = encode(&page, &opts(c));
        // Missing initial EOL (MR: also missing the tag bit).
        let stripped = drop_bits(&data, if c == Compression::MR { 13 } else { 12 });
        let res = decode(&stripped, c, 1728, Resolution::Fine).unwrap();
        assert_eq!(res.bitmap, page, "{c:?} missing EOL");
        assert_eq!(res.bad_rows, 0);
        // Leading fill bits and several EOLs.
        let padded = prepend_bits(&("0".repeat(37) + "000000000001" + "0000"), &data);
        let res = decode(&padded, c, 1728, Resolution::Fine).unwrap();
        assert_eq!(res.bitmap, page, "{c:?} leading fill");
        // Leading garbage (no long zero runs) followed by the stream.
        let garbage: String = (0..200)
            .map(|i| if i % 3 == 0 { '0' } else { '1' })
            .collect();
        let res = decode(&prepend_bits(&garbage, &data), c, 1728, Resolution::Fine).unwrap();
        assert_eq!(res.bitmap, page, "{c:?} leading garbage");
    }
}

#[test]
fn truncated_streams() {
    let mut rng = StdRng::seed_from_u64(13);
    let page = text_page(&mut rng, 1728, 400, Resolution::Fine);
    for c in ALL {
        let data = encode(&page, &opts(c));
        for frac in [0.1, 0.5, 0.9] {
            let cut = &data[..(data.len() as f64 * frac) as usize];
            let res = decode(cut, c, 1728, Resolution::Fine).unwrap();
            let h = res.bitmap.height;
            assert!(h > 0 && h < 400, "{c:?} {frac}: {h}");
            for y in 0..h {
                assert_eq!(res.bitmap.row(y), page.row(y), "{c:?} {frac} row {y}");
            }
        }
        assert!(decode(&[], c, 1728, Resolution::Fine).is_err());
    }
}

#[test]
fn bit_flip_resilience_mh_mr() {
    let mut rng = StdRng::seed_from_u64(21);
    let page = text_page(&mut rng, 1728, 1000, Resolution::Fine);
    for c in [Compression::MH, Compression::MR] {
        let data = encode(&page, &opts(c));
        for trial in 0..20 {
            let mut bad = data.clone();
            let flips = 1 + trial % 10;
            for _ in 0..flips {
                let bit = rng.random_range(16..bad.len() * 8 - 100);
                bad[bit / 8] ^= 1 << (bit % 8);
            }
            let res = decode(&bad, c, 1728, Resolution::Fine).expect("decodes");
            let h = res.bitmap.height;
            // Each flip can at worst merge/split a few rows around the error.
            assert!(
                h.abs_diff(1000) <= 3 * flips as u32,
                "{c:?} height {h} after {flips} flips"
            );
            let same = (0..h.min(1000))
                .filter(|&y| res.bitmap.row(y) == page.row(y))
                .count();
            let max_damage = flips * if c == Compression::MR { 8 } else { 3 } + 3 * flips;
            if h == 1000 {
                assert!(
                    1000 - same <= max_damage,
                    "{c:?}: {} damaged rows after {flips} flips",
                    1000 - same
                );
            }
            assert!(
                res.bad_rows as usize <= max_damage,
                "{c:?}: bad_rows {}",
                res.bad_rows
            );
        }
    }
}

#[test]
fn bit_flip_counts_bad_rows() {
    // A flip inside a row's data must be detected in the vast majority of cases.
    let mut rng = StdRng::seed_from_u64(77);
    let page = text_page(&mut rng, 1728, 300, Resolution::Fine);
    for c in [Compression::MH, Compression::MR] {
        let data = encode(&page, &opts(c));
        let mut detected = 0;
        for _ in 0..50 {
            let mut bad = data.clone();
            let bit = rng.random_range(16..bad.len() * 8 - 100);
            bad[bit / 8] ^= 1 << (bit % 8);
            let res = decode(&bad, c, 1728, Resolution::Fine).unwrap();
            if res.bad_rows > 0 || res.bitmap != page {
                if res.bad_rows > 0 {
                    detected += 1;
                }
            } else {
                detected += 1; // flip in fill/irrelevant position
            }
        }
        assert!(detected >= 40, "{c:?}: only {detected}/50 detected");
    }
}

#[test]
fn mmr_error_conceals_rest_of_page() {
    let mut rng = StdRng::seed_from_u64(31);
    let page = text_page(&mut rng, 1728, 2287, Resolution::Fine);
    let data = encode(&page, &opts(Compression::MMR));
    let mut bad = data.clone();
    let pos = data.len() / 2;
    bad[pos] ^= 0xFF;
    bad[pos + 1] ^= 0x5A;
    let res = decode(&bad, Compression::MMR, 1728, Resolution::Fine).unwrap();
    assert!(res.bad_rows > 0);
    assert_eq!(res.bitmap.height, 2287);
    // Rows well before the damage are intact.
    for y in 0..800 {
        assert_eq!(res.bitmap.row(y), page.row(y), "row {y}");
    }
}

#[test]
fn random_garbage_never_panics() {
    let mut rng = StdRng::seed_from_u64(99);
    for _ in 0..300 {
        let len = rng.random_range(0..4000);
        let data: Vec<u8> = (0..len).map(|_| rng.random()).collect();
        for c in ALL {
            for w in [1728, 13] {
                let _ = decode(&data, c, w, Resolution::Fine);
                let mut o = DecodeOptions::new(c, w, Resolution::Fine);
                o.rows = 50;
                o.no_eols = true;
                o.byte_aligned_rows = true;
                if let Ok(r) = decode_with(&data, &o) {
                    assert_eq!(r.bitmap.height, 50);
                }
            }
        }
    }
    // Long zero runs, all ones.
    for c in ALL {
        let _ = decode(&[0u8; 5000], c, 1728, Resolution::Fine);
        let _ = decode(&[0xFFu8; 5000], c, 1728, Resolution::Fine);
    }
}

#[test]
fn rows_hint_pads_and_truncates() {
    let mut rng = StdRng::seed_from_u64(41);
    let page = text_page(&mut rng, 1728, 100, Resolution::Fine);
    for c in ALL {
        let data = encode(
            &page,
            &EncodeOptions {
                compression: c,
                min_bits_per_row: 0,
                end_of_page: false,
            },
        );
        let mut o = DecodeOptions::new(c, 1728, Resolution::Fine);
        o.rows = 60;
        let r = decode_with(&data, &o).unwrap();
        assert_eq!(r.bitmap.height, 60);
        assert_eq!(r.bitmap.data[..], page.data[..60 * 216]);
        o.rows = 120;
        let r = decode_with(&data, &o).unwrap();
        assert_eq!(r.bitmap.height, 120);
        assert_eq!(r.bad_rows, 20);
    }
}

#[test]
fn performance_a4_fine() {
    let mut rng = StdRng::seed_from_u64(55);
    let page = text_page(&mut rng, 1728, 2287, Resolution::Fine);
    for c in ALL {
        let t = std::time::Instant::now();
        let n = 10;
        let mut data = Vec::new();
        for _ in 0..n {
            data = encode(&page, &opts(c));
        }
        let enc = t.elapsed() / n;
        let t = std::time::Instant::now();
        for _ in 0..n {
            let r = decode(&data, c, 1728, Resolution::Fine).unwrap();
            assert_eq!(r.bitmap.height, 2287);
        }
        let dec = t.elapsed() / n;
        println!(
            "{c:?}: {} bytes, encode {enc:?}, decode {dec:?}",
            data.len()
        );
        // Generous bound to stay robust on slow CI machines (debug builds are optimized
        // via the workspace test profile).
        assert!(
            enc.as_millis() < 100 && dec.as_millis() < 100,
            "{c:?}: {enc:?} {dec:?}"
        );
    }
}
