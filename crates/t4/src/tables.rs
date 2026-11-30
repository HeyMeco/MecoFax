//! ITU-T T.4 code tables (Tables 1/T.4, 2/T.4, 3/T.4 and 4/T.4).
//!
//! Codes are given as `(bits, length)` where `bits` holds the code word in transmission
//! order with the first transmitted bit as the most significant of the `length` bits.

/// A code word: value (first transmitted bit is the MSB of `len` bits) and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Code(pub u16, pub u8);

/// White terminating codes, run lengths 0..=63.
pub(crate) const WHITE_TERM: [Code; 64] = [
    Code(0b00110101, 8),
    Code(0b000111, 6),
    Code(0b0111, 4),
    Code(0b1000, 4),
    Code(0b1011, 4),
    Code(0b1100, 4),
    Code(0b1110, 4),
    Code(0b1111, 4),
    Code(0b10011, 5),
    Code(0b10100, 5),
    Code(0b00111, 5),
    Code(0b01000, 5),
    Code(0b001000, 6),
    Code(0b000011, 6),
    Code(0b110100, 6),
    Code(0b110101, 6),
    Code(0b101010, 6),
    Code(0b101011, 6),
    Code(0b0100111, 7),
    Code(0b0001100, 7),
    Code(0b0001000, 7),
    Code(0b0010111, 7),
    Code(0b0000011, 7),
    Code(0b0000100, 7),
    Code(0b0101000, 7),
    Code(0b0101011, 7),
    Code(0b0010011, 7),
    Code(0b0100100, 7),
    Code(0b0011000, 7),
    Code(0b00000010, 8),
    Code(0b00000011, 8),
    Code(0b00011010, 8),
    Code(0b00011011, 8),
    Code(0b00010010, 8),
    Code(0b00010011, 8),
    Code(0b00010100, 8),
    Code(0b00010101, 8),
    Code(0b00010110, 8),
    Code(0b00010111, 8),
    Code(0b00101000, 8),
    Code(0b00101001, 8),
    Code(0b00101010, 8),
    Code(0b00101011, 8),
    Code(0b00101100, 8),
    Code(0b00101101, 8),
    Code(0b00000100, 8),
    Code(0b00000101, 8),
    Code(0b00001010, 8),
    Code(0b00001011, 8),
    Code(0b01010010, 8),
    Code(0b01010011, 8),
    Code(0b01010100, 8),
    Code(0b01010101, 8),
    Code(0b00100100, 8),
    Code(0b00100101, 8),
    Code(0b01011000, 8),
    Code(0b01011001, 8),
    Code(0b01011010, 8),
    Code(0b01011011, 8),
    Code(0b01001010, 8),
    Code(0b01001011, 8),
    Code(0b00110010, 8),
    Code(0b00110011, 8),
    Code(0b00110100, 8),
];

/// White make-up codes for 64, 128, ..., 1728 (index = run / 64 - 1).
pub(crate) const WHITE_MAKEUP: [Code; 27] = [
    Code(0b11011, 5),
    Code(0b10010, 5),
    Code(0b010111, 6),
    Code(0b0110111, 7),
    Code(0b00110110, 8),
    Code(0b00110111, 8),
    Code(0b01100100, 8),
    Code(0b01100101, 8),
    Code(0b01101000, 8),
    Code(0b01100111, 8),
    Code(0b011001100, 9),
    Code(0b011001101, 9),
    Code(0b011010010, 9),
    Code(0b011010011, 9),
    Code(0b011010100, 9),
    Code(0b011010101, 9),
    Code(0b011010110, 9),
    Code(0b011010111, 9),
    Code(0b011011000, 9),
    Code(0b011011001, 9),
    Code(0b011011010, 9),
    Code(0b011011011, 9),
    Code(0b010011000, 9),
    Code(0b010011001, 9),
    Code(0b010011010, 9),
    Code(0b011000, 6),
    Code(0b010011011, 9),
];

/// Black terminating codes, run lengths 0..=63.
pub(crate) const BLACK_TERM: [Code; 64] = [
    Code(0b0000110111, 10),
    Code(0b010, 3),
    Code(0b11, 2),
    Code(0b10, 2),
    Code(0b011, 3),
    Code(0b0011, 4),
    Code(0b0010, 4),
    Code(0b00011, 5),
    Code(0b000101, 6),
    Code(0b000100, 6),
    Code(0b0000100, 7),
    Code(0b0000101, 7),
    Code(0b0000111, 7),
    Code(0b00000100, 8),
    Code(0b00000111, 8),
    Code(0b000011000, 9),
    Code(0b0000010111, 10),
    Code(0b0000011000, 10),
    Code(0b0000001000, 10),
    Code(0b00001100111, 11),
    Code(0b00001101000, 11),
    Code(0b00001101100, 11),
    Code(0b00000110111, 11),
    Code(0b00000101000, 11),
    Code(0b00000010111, 11),
    Code(0b00000011000, 11),
    Code(0b000011001010, 12),
    Code(0b000011001011, 12),
    Code(0b000011001100, 12),
    Code(0b000011001101, 12),
    Code(0b000001101000, 12),
    Code(0b000001101001, 12),
    Code(0b000001101010, 12),
    Code(0b000001101011, 12),
    Code(0b000011010010, 12),
    Code(0b000011010011, 12),
    Code(0b000011010100, 12),
    Code(0b000011010101, 12),
    Code(0b000011010110, 12),
    Code(0b000011010111, 12),
    Code(0b000001101100, 12),
    Code(0b000001101101, 12),
    Code(0b000011011010, 12),
    Code(0b000011011011, 12),
    Code(0b000001010100, 12),
    Code(0b000001010101, 12),
    Code(0b000001010110, 12),
    Code(0b000001010111, 12),
    Code(0b000001100100, 12),
    Code(0b000001100101, 12),
    Code(0b000001010010, 12),
    Code(0b000001010011, 12),
    Code(0b000000100100, 12),
    Code(0b000000110111, 12),
    Code(0b000000111000, 12),
    Code(0b000000100111, 12),
    Code(0b000000101000, 12),
    Code(0b000001011000, 12),
    Code(0b000001011001, 12),
    Code(0b000000101011, 12),
    Code(0b000000101100, 12),
    Code(0b000001011010, 12),
    Code(0b000001100110, 12),
    Code(0b000001100111, 12),
];

/// Black make-up codes for 64, 128, ..., 1728 (index = run / 64 - 1).
pub(crate) const BLACK_MAKEUP: [Code; 27] = [
    Code(0b0000001111, 10),
    Code(0b000011001000, 12),
    Code(0b000011001001, 12),
    Code(0b000001011011, 12),
    Code(0b000000110011, 12),
    Code(0b000000110100, 12),
    Code(0b000000110101, 12),
    Code(0b0000001101100, 13),
    Code(0b0000001101101, 13),
    Code(0b0000001001010, 13),
    Code(0b0000001001011, 13),
    Code(0b0000001001100, 13),
    Code(0b0000001001101, 13),
    Code(0b0000001110010, 13),
    Code(0b0000001110011, 13),
    Code(0b0000001110100, 13),
    Code(0b0000001110101, 13),
    Code(0b0000001110110, 13),
    Code(0b0000001110111, 13),
    Code(0b0000001010010, 13),
    Code(0b0000001010011, 13),
    Code(0b0000001010100, 13),
    Code(0b0000001010101, 13),
    Code(0b0000001011010, 13),
    Code(0b0000001011011, 13),
    Code(0b0000001100100, 13),
    Code(0b0000001100101, 13),
];

/// Extended make-up codes (both colours) for 1792, 1856, ..., 2560
/// (index = (run - 1792) / 64).
pub(crate) const EXT_MAKEUP: [Code; 13] = [
    Code(0b00000001000, 11),
    Code(0b00000001100, 11),
    Code(0b00000001101, 11),
    Code(0b000000010010, 12),
    Code(0b000000010011, 12),
    Code(0b000000010100, 12),
    Code(0b000000010101, 12),
    Code(0b000000010110, 12),
    Code(0b000000010111, 12),
    Code(0b000000011100, 12),
    Code(0b000000011101, 12),
    Code(0b000000011110, 12),
    Code(0b000000011111, 12),
];

/// End of line.
pub(crate) const EOL: Code = Code(0b000000000001, 12);

// Two-dimensional mode codes (Table 4/T.4).
pub(crate) const MODE_PASS: Code = Code(0b0001, 4);
pub(crate) const MODE_HORIZONTAL: Code = Code(0b001, 3);
/// Vertical mode codes for a1 - b1 = -3..=3 (index = delta + 3).
pub(crate) const MODE_VERTICAL: [Code; 7] = [
    Code(0b0000010, 7), // VL3
    Code(0b000010, 6),  // VL2
    Code(0b010, 3),     // VL1
    Code(0b1, 1),       // V0
    Code(0b011, 3),     // VR1
    Code(0b000011, 6),  // VR2
    Code(0b0000011, 7), // VR3
];
/// Prefix of the 2-D extension code (0000001xxx).
pub(crate) const MODE_EXTENSION_PREFIX: Code = Code(0b0000001, 7);

/// Number of bits used to index the decoding lookup tables.
pub(crate) const LOOKUP_BITS: u32 = 13;

/// What a lookup table entry stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Invalid,
    Terminating,
    Makeup,
    Eol,
    Pass,
    Horizontal,
    Vertical,
    Extension,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub kind: Kind,
    pub len: u8,
    /// Run length (runs) or `delta + 3` (vertical mode).
    pub value: u16,
}

const INVALID: Entry = Entry {
    kind: Kind::Invalid,
    len: 0,
    value: 0,
};

/// Decoding tables indexed by the next [`LOOKUP_BITS`] bits of the stream with the first
/// transmitted bit in the least significant position (the LSB-first packing order).
pub(crate) struct Tables {
    pub white: Vec<Entry>,
    pub black: Vec<Entry>,
    pub mode: Vec<Entry>,
}

fn insert(table: &mut [Entry], code: Code, entry: Entry) {
    let Code(bits, len) = code;
    let len = len as u32;
    debug_assert!(len <= LOOKUP_BITS);
    // Reverse the code so that the first transmitted bit is bit 0.
    let rev = (bits as u32).reverse_bits() >> (32 - len);
    let step = 1u32 << len;
    let mut idx = rev;
    while idx < (1 << LOOKUP_BITS) {
        debug_assert!(
            table[idx as usize].kind == Kind::Invalid,
            "codes are not prefix free"
        );
        table[idx as usize] = Entry {
            len: len as u8,
            ..entry
        };
        idx += step;
    }
}

fn run_table(term: &[Code; 64], makeup: &[Code; 27]) -> Vec<Entry> {
    let mut t = vec![INVALID; 1 << LOOKUP_BITS];
    for (run, &c) in term.iter().enumerate() {
        insert(
            &mut t,
            c,
            Entry {
                kind: Kind::Terminating,
                len: 0,
                value: run as u16,
            },
        );
    }
    for (i, &c) in makeup.iter().enumerate() {
        insert(
            &mut t,
            c,
            Entry {
                kind: Kind::Makeup,
                len: 0,
                value: (i as u16 + 1) * 64,
            },
        );
    }
    for (i, &c) in EXT_MAKEUP.iter().enumerate() {
        insert(
            &mut t,
            c,
            Entry {
                kind: Kind::Makeup,
                len: 0,
                value: 1792 + i as u16 * 64,
            },
        );
    }
    insert(
        &mut t,
        EOL,
        Entry {
            kind: Kind::Eol,
            len: 0,
            value: 0,
        },
    );
    t
}

fn mode_table() -> Vec<Entry> {
    let mut t = vec![INVALID; 1 << LOOKUP_BITS];
    insert(
        &mut t,
        MODE_PASS,
        Entry {
            kind: Kind::Pass,
            len: 0,
            value: 0,
        },
    );
    insert(
        &mut t,
        MODE_HORIZONTAL,
        Entry {
            kind: Kind::Horizontal,
            len: 0,
            value: 0,
        },
    );
    for (i, &c) in MODE_VERTICAL.iter().enumerate() {
        insert(
            &mut t,
            c,
            Entry {
                kind: Kind::Vertical,
                len: 0,
                value: i as u16,
            },
        );
    }
    insert(
        &mut t,
        MODE_EXTENSION_PREFIX,
        Entry {
            kind: Kind::Extension,
            len: 0,
            value: 0,
        },
    );
    insert(
        &mut t,
        EOL,
        Entry {
            kind: Kind::Eol,
            len: 0,
            value: 0,
        },
    );
    t
}

pub(crate) fn tables() -> &'static Tables {
    static TABLES: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| Tables {
        white: run_table(&WHITE_TERM, &WHITE_MAKEUP),
        black: run_table(&BLACK_TERM, &BLACK_MAKEUP),
        mode: mode_table(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(c: Code) -> String {
        format!("{:0width$b}", c.0, width = c.1 as usize)
    }

    #[test]
    fn known_code_words() {
        // Spot checks against Tables 2/T.4 and 3/T.4.
        assert_eq!(bits(WHITE_TERM[0]), "00110101");
        assert_eq!(bits(WHITE_TERM[1]), "000111");
        assert_eq!(bits(WHITE_TERM[2]), "0111");
        assert_eq!(bits(WHITE_TERM[29]), "00000010");
        assert_eq!(bits(WHITE_TERM[63]), "00110100");
        assert_eq!(bits(BLACK_TERM[0]), "0000110111");
        assert_eq!(bits(BLACK_TERM[1]), "010");
        assert_eq!(bits(BLACK_TERM[2]), "11");
        assert_eq!(bits(BLACK_TERM[3]), "10");
        assert_eq!(bits(BLACK_TERM[63]), "000001100111");
        assert_eq!(bits(WHITE_MAKEUP[0]), "11011"); // 64
        assert_eq!(bits(WHITE_MAKEUP[25]), "011000"); // 1664
        assert_eq!(bits(WHITE_MAKEUP[26]), "010011011"); // 1728
        assert_eq!(bits(BLACK_MAKEUP[0]), "0000001111"); // 64
        assert_eq!(bits(BLACK_MAKEUP[26]), "0000001100101"); // 1728
        assert_eq!(bits(EXT_MAKEUP[0]), "00000001000"); // 1792
        assert_eq!(bits(EXT_MAKEUP[12]), "000000011111"); // 2560
        assert_eq!(bits(EOL), "000000000001");
        assert_eq!(bits(MODE_PASS), "0001");
        assert_eq!(bits(MODE_HORIZONTAL), "001");
        assert_eq!(bits(MODE_VERTICAL[3]), "1");
        assert_eq!(bits(MODE_VERTICAL[4]), "011");
        assert_eq!(bits(MODE_VERTICAL[0]), "0000010");
    }

    fn assert_prefix_free(codes: &[Code]) {
        for (i, a) in codes.iter().enumerate() {
            for (j, b) in codes.iter().enumerate() {
                if i == j {
                    continue;
                }
                let (sa, sb) = (bits(*a), bits(*b));
                assert!(!sb.starts_with(&sa), "{sa} is a prefix of {sb}");
            }
        }
    }

    #[test]
    fn tables_are_prefix_free_and_complete() {
        for (term, makeup) in [(&WHITE_TERM, &WHITE_MAKEUP), (&BLACK_TERM, &BLACK_MAKEUP)] {
            let mut all: Vec<Code> = term.to_vec();
            all.extend_from_slice(makeup);
            all.extend_from_slice(&EXT_MAKEUP);
            all.push(EOL);
            assert_prefix_free(&all);
            // Kraft sum: the run-length codes plus EOL and the invalid all-zero prefixes
            // must not exceed 1.
            let kraft: f64 = all.iter().map(|c| 0.5f64.powi(c.1 as i32)).sum();
            assert!(kraft <= 1.0, "{kraft}");
        }
        let mut modes = vec![MODE_PASS, MODE_HORIZONTAL, MODE_EXTENSION_PREFIX, EOL];
        modes.extend_from_slice(&MODE_VERTICAL);
        assert_prefix_free(&modes);
        // Building the lookup tables asserts prefix-freeness again in debug builds.
        let t = tables();
        assert_eq!(t.white.len(), 1 << LOOKUP_BITS);
    }

    #[test]
    fn white_codes_kraft_sum_is_nearly_one() {
        // The white code is complete except for the all-zero (fill/EOL) branch.
        let mut all: Vec<Code> = WHITE_TERM.to_vec();
        all.extend_from_slice(&WHITE_MAKEUP);
        all.extend_from_slice(&EXT_MAKEUP);
        let kraft: f64 = all.iter().map(|c| 0.5f64.powi(c.1 as i32)).sum();
        // Missing: 0000000 prefix minus extension codes; the remainder is the 8-zero branch.
        assert!((kraft - (1.0 - 1.0 / 256.0)).abs() < 1e-9, "{kraft}");
    }
}
