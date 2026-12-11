//! Double Metaphone, a line-by-line port of double_metaphone.cc from the DoubleMetaphone 1.2
//! Python package (Maurice Aubrey's C version of Lawrence Philips' algorithm, Artistic License
//! 2.0, see model/LICENSE-doublemetaphone), which probablepeople uses for its token features.
//! Like the C++ code it works on the UTF-8 bytes: only ASCII letters are upper-cased, and the
//! bytes 0xC7 and 0xD1 (Latin-1 Ç and Ñ, which in UTF-8 are lead bytes, e.g. of Cyrillic р..я)
//! are coded "S" and "N". Both codes are cut to 32 characters.

// Kept rule for rule with the C++ code, so some rules have the same outcome.
#![allow(clippy::if_same_then_else)]

const MAX_LENGTH: usize = 32;

struct Word {
    s: Vec<u8>,
}

impl Word {
    fn get_at(&self, pos: i64) -> u8 {
        if pos < 0 || pos as usize >= self.s.len() {
            0
        } else {
            self.s[pos as usize]
        }
    }

    /// StringAt: does any of `tests` (all `len` bytes long) start at `start`?
    fn at(&self, start: i64, tests: &[&str]) -> bool {
        if start < 0 || start as usize >= self.s.len() {
            return false;
        }
        let rest = &self.s[start as usize..];
        tests.iter().any(|t| rest.starts_with(t.as_bytes()))
    }

    fn is_vowel(&self, pos: i64) -> bool {
        matches!(self.get_at(pos), b'A' | b'E' | b'I' | b'O' | b'U' | b'Y')
    }

    fn slavo_germanic(&self) -> bool {
        let has = |n: &[u8]| self.s.windows(n.len()).any(|w| w == n);
        has(b"W") || has(b"K") || has(b"CZ")
    }
}

/// doublemetaphone(s): the primary and the secondary code.
pub fn double_metaphone(word: &str) -> (String, String) {
    let length = word.len() as i64;
    let last = length - 1;
    let mut s: Vec<u8> = word.as_bytes().to_vec();
    s.extend_from_slice(b"     ");
    s.make_ascii_uppercase();
    let o = Word { s };
    let mut current: i64 = 0;
    let mut p = String::new();
    let mut q = String::new();
    macro_rules! add {
        ($a:expr, $b:expr) => {{
            p.push_str($a);
            q.push_str($b);
        }};
    }

    if o.at(0, &["GN", "KN", "PN", "WR", "PS"]) {
        current += 1;
    }
    if o.get_at(0) == b'X' {
        add!("S", "S");
        current += 1;
    }

    while p.len() < MAX_LENGTH || q.len() < MAX_LENGTH {
        if current >= length {
            break;
        }
        let c = current;
        match o.get_at(c) {
            b'A' | b'E' | b'I' | b'O' | b'U' | b'Y' => {
                if c == 0 {
                    add!("A", "A");
                }
                current += 1;
            }
            b'B' => {
                add!("P", "P");
                current += if o.get_at(c + 1) == b'B' { 2 } else { 1 };
            }
            0xC7 => {
                add!("S", "S");
                current += 1;
            }
            b'C' => {
                if c > 1
                    && !o.is_vowel(c - 2)
                    && o.at(c - 1, &["ACH"])
                    && o.get_at(c + 2) != b'I'
                    && (o.get_at(c + 2) != b'E' || o.at(c - 2, &["BACHER", "MACHER"]))
                {
                    add!("K", "K");
                    current += 2;
                } else if c == 0 && o.at(c, &["CAESAR"]) {
                    add!("S", "S");
                    current += 2;
                } else if o.at(c, &["CHIA"]) {
                    add!("K", "K");
                    current += 2;
                } else if o.at(c, &["CH"]) {
                    if c > 0 && o.at(c, &["CHAE"]) {
                        add!("K", "X");
                    } else if c == 0 && (o.at(c + 1, &["HARAC", "HARIS"]) || o.at(c + 1, &["HOR", "HYM", "HIA", "HEM"])) && !o.at(0, &["CHORE"]) {
                        add!("K", "K");
                    } else if o.at(0, &["VAN ", "VON "])
                        || o.at(0, &["SCH"])
                        || o.at(c - 2, &["ORCHES", "ARCHIT", "ORCHID"])
                        || o.at(c + 2, &["T", "S"])
                        || ((o.at(c - 1, &["A", "O", "U", "E"]) || c == 0) && o.at(c + 2, &["L", "R", "N", "M", "B", "H", "F", "V", "W", " "]))
                    {
                        add!("K", "K");
                    } else if c > 0 {
                        if o.at(0, &["MC"]) {
                            add!("K", "K");
                        } else {
                            add!("X", "K");
                        }
                    } else {
                        add!("X", "X");
                    }
                    current += 2;
                } else if o.at(c, &["CZ"]) && !o.at(c - 2, &["WICZ"]) {
                    add!("S", "X");
                    current += 2;
                } else if o.at(c + 1, &["CIA"]) {
                    add!("X", "X");
                    current += 3;
                } else if o.at(c, &["CC"]) && !(c == 1 && o.get_at(0) == b'M') {
                    if o.at(c + 2, &["I", "E", "H"]) && !o.at(c + 2, &["HU"]) {
                        if (c == 1 && o.get_at(c - 1) == b'A') || o.at(c - 1, &["UCCEE", "UCCES"]) {
                            add!("KS", "KS");
                        } else {
                            add!("X", "X");
                        }
                        current += 3;
                    } else {
                        add!("K", "K");
                        current += 2;
                    }
                } else if o.at(c, &["CK", "CG", "CQ"]) {
                    add!("K", "K");
                    current += 2;
                } else if o.at(c, &["CI", "CE", "CY"]) {
                    if o.at(c, &["CIO", "CIE", "CIA"]) {
                        add!("S", "X");
                    } else {
                        add!("S", "S");
                    }
                    current += 2;
                } else {
                    add!("K", "K");
                    current += if o.at(c + 1, &[" C", " Q", " G"]) {
                        3
                    } else if o.at(c + 1, &["C", "K", "Q"]) && !o.at(c + 1, &["CE", "CI"]) {
                        2
                    } else {
                        1
                    };
                }
            }
            b'D' => {
                if o.at(c, &["DG"]) {
                    if o.at(c + 2, &["I", "E", "Y"]) {
                        add!("J", "J");
                        current += 3;
                    } else {
                        add!("TK", "TK");
                        current += 2;
                    }
                } else if o.at(c, &["DT", "DD"]) {
                    add!("T", "T");
                    current += 2;
                } else {
                    add!("T", "T");
                    current += 1;
                }
            }
            b'F' => {
                current += if o.get_at(c + 1) == b'F' { 2 } else { 1 };
                add!("F", "F");
            }
            b'G' => {
                if o.get_at(c + 1) == b'H' {
                    if c > 0 && !o.is_vowel(c - 1) {
                        add!("K", "K");
                        current += 2;
                    } else if c == 0 {
                        if o.get_at(c + 2) == b'I' {
                            add!("J", "J");
                        } else {
                            add!("K", "K");
                        }
                        current += 2;
                    } else if (c > 1 && o.at(c - 2, &["B", "H", "D"])) || (c > 2 && o.at(c - 3, &["B", "H", "D"])) || (c > 3 && o.at(c - 4, &["B", "H"])) {
                        current += 2;
                    } else {
                        if c > 2 && o.get_at(c - 1) == b'U' && o.at(c - 3, &["C", "G", "L", "R", "T"]) {
                            add!("F", "F");
                        } else if c > 0 && o.get_at(c - 1) != b'I' {
                            add!("K", "K");
                        }
                        current += 2;
                    }
                } else if o.get_at(c + 1) == b'N' {
                    if c == 1 && o.is_vowel(0) && !o.slavo_germanic() {
                        add!("KN", "N");
                    } else if !o.at(c + 2, &["EY"]) && o.get_at(c + 1) != b'Y' && !o.slavo_germanic() {
                        add!("N", "KN");
                    } else {
                        add!("KN", "KN");
                    }
                    current += 2;
                } else if o.at(c + 1, &["LI"]) && !o.slavo_germanic() {
                    add!("KL", "L");
                    current += 2;
                } else if c == 0 && (o.get_at(c + 1) == b'Y' || o.at(c + 1, &["ES", "EP", "EB", "EL", "EY", "IB", "IL", "IN", "IE", "EI", "ER"])) {
                    add!("K", "J");
                    current += 2;
                } else if (o.at(c + 1, &["ER"]) || o.get_at(c + 1) == b'Y')
                    && !o.at(0, &["DANGER", "RANGER", "MANGER"])
                    && !o.at(c - 1, &["E", "I"])
                    && !o.at(c - 1, &["RGY", "OGY"])
                {
                    add!("K", "J");
                    current += 2;
                } else if o.at(c + 1, &["E", "I", "Y"]) || o.at(c - 1, &["AGGI", "OGGI"]) {
                    if o.at(0, &["VAN ", "VON "]) || o.at(0, &["SCH"]) || o.at(c + 1, &["ET"]) {
                        add!("K", "K");
                    } else if o.at(c + 1, &["IER "]) {
                        add!("J", "J");
                    } else {
                        add!("J", "K");
                    }
                    current += 2;
                } else {
                    current += if o.get_at(c + 1) == b'G' { 2 } else { 1 };
                    add!("K", "K");
                }
            }
            b'H' => {
                if (c == 0 || o.is_vowel(c - 1)) && o.is_vowel(c + 1) {
                    add!("H", "H");
                    current += 2;
                } else {
                    current += 1;
                }
            }
            b'J' => {
                if o.at(c, &["JOSE"]) || o.at(0, &["SAN "]) {
                    if (c == 0 && o.get_at(c + 4) == b' ') || o.at(0, &["SAN "]) {
                        add!("H", "H");
                    } else {
                        add!("J", "H");
                    }
                    current += 1;
                } else {
                    if c == 0 && !o.at(c, &["JOSE"]) {
                        add!("J", "A");
                    } else if o.is_vowel(c - 1) && !o.slavo_germanic() && (o.get_at(c + 1) == b'A' || o.get_at(c + 1) == b'O') {
                        add!("J", "H");
                    } else if c == last {
                        add!("J", "");
                    } else if !o.at(c + 1, &["L", "T", "K", "S", "N", "M", "B", "Z"]) && !o.at(c - 1, &["S", "K", "L"]) {
                        add!("J", "J");
                    }
                    current += if o.get_at(c + 1) == b'J' { 2 } else { 1 };
                }
            }
            b'K' => {
                current += if o.get_at(c + 1) == b'K' { 2 } else { 1 };
                add!("K", "K");
            }
            b'L' => {
                if o.get_at(c + 1) == b'L' {
                    if (c == length - 3 && o.at(c - 1, &["ILLO", "ILLA", "ALLE"]))
                        || ((o.at(last - 1, &["AS", "OS"]) || o.at(last, &["A", "O"])) && o.at(c - 1, &["ALLE"]))
                    {
                        add!("L", "");
                        current += 2;
                        continue;
                    }
                    current += 2;
                } else {
                    current += 1;
                }
                add!("L", "L");
            }
            b'M' => {
                if (o.at(c - 1, &["UMB"]) && (c + 1 == last || o.at(c + 2, &["ER"]))) || o.get_at(c + 1) == b'M' {
                    current += 2;
                } else {
                    current += 1;
                }
                add!("M", "M");
            }
            b'N' => {
                current += if o.get_at(c + 1) == b'N' { 2 } else { 1 };
                add!("N", "N");
            }
            0xD1 => {
                current += 1;
                add!("N", "N");
            }
            b'P' => {
                if o.get_at(c + 1) == b'H' {
                    add!("F", "F");
                    current += 2;
                } else {
                    current += if o.at(c + 1, &["P", "B"]) { 2 } else { 1 };
                    add!("P", "P");
                }
            }
            b'Q' => {
                current += if o.get_at(c + 1) == b'Q' { 2 } else { 1 };
                add!("K", "K");
            }
            b'R' => {
                if c == last && !o.slavo_germanic() && o.at(c - 2, &["IE"]) && !o.at(c - 4, &["ME", "MA"]) {
                    add!("", "R");
                } else {
                    add!("R", "R");
                }
                current += if o.get_at(c + 1) == b'R' { 2 } else { 1 };
            }
            b'S' => {
                if o.at(c - 1, &["ISL", "YSL"]) {
                    current += 1;
                } else if c == 0 && o.at(c, &["SUGAR"]) {
                    add!("X", "S");
                    current += 1;
                } else if o.at(c, &["SH"]) {
                    if o.at(c + 1, &["HEIM", "HOEK", "HOLM", "HOLZ"]) {
                        add!("S", "S");
                    } else {
                        add!("X", "X");
                    }
                    current += 2;
                } else if o.at(c, &["SIO", "SIA"]) || o.at(c, &["SIAN"]) {
                    if !o.slavo_germanic() {
                        add!("S", "X");
                    } else {
                        add!("S", "S");
                    }
                    current += 3;
                } else if (c == 0 && o.at(c + 1, &["M", "N", "L", "W"])) || o.at(c + 1, &["Z"]) {
                    add!("S", "X");
                    current += if o.at(c + 1, &["Z"]) { 2 } else { 1 };
                } else if o.at(c, &["SC"]) {
                    if o.get_at(c + 2) == b'H' {
                        if o.at(c + 3, &["OO", "ER", "EN", "UY", "ED", "EM"]) {
                            if o.at(c + 3, &["ER", "EN"]) {
                                add!("X", "SK");
                            } else {
                                add!("SK", "SK");
                            }
                        } else if c == 0 && !o.is_vowel(3) && o.get_at(3) != b'W' {
                            add!("X", "S");
                        } else {
                            add!("X", "X");
                        }
                    } else if o.at(c + 2, &["I", "E", "Y"]) {
                        add!("S", "S");
                    } else {
                        add!("SK", "SK");
                    }
                    current += 3;
                } else {
                    if c == last && o.at(c - 2, &["AI", "OI"]) {
                        add!("", "S");
                    } else {
                        add!("S", "S");
                    }
                    current += if o.at(c + 1, &["S", "Z"]) { 2 } else { 1 };
                }
            }
            b'T' => {
                if o.at(c, &["TION"]) || o.at(c, &["TIA", "TCH"]) {
                    add!("X", "X");
                    current += 3;
                } else if o.at(c, &["TH"]) || o.at(c, &["TTH"]) {
                    if o.at(c + 2, &["OM", "AM"]) || o.at(0, &["VAN ", "VON "]) || o.at(0, &["SCH"]) {
                        add!("T", "T");
                    } else {
                        add!("0", "T");
                    }
                    current += 2;
                } else {
                    current += if o.at(c + 1, &["T", "D"]) { 2 } else { 1 };
                    add!("T", "T");
                }
            }
            b'V' => {
                current += if o.get_at(c + 1) == b'V' { 2 } else { 1 };
                add!("F", "F");
            }
            b'W' => {
                if o.at(c, &["WR"]) {
                    add!("R", "R");
                    current += 2;
                    continue;
                }
                if c == 0 && (o.is_vowel(c + 1) || o.at(c, &["WH"])) {
                    if o.is_vowel(c + 1) {
                        add!("A", "F");
                    } else {
                        add!("A", "A");
                    }
                }
                if (c == last && o.is_vowel(c - 1)) || o.at(c - 1, &["EWSKI", "EWSKY", "OWSKI", "OWSKY"]) || o.at(0, &["SCH"]) {
                    add!("", "F");
                    current += 1;
                } else if o.at(c, &["WICZ", "WITZ"]) {
                    add!("TS", "FX");
                    current += 4;
                } else {
                    current += 1;
                }
            }
            b'X' => {
                if !(c == last && (o.at(c - 3, &["IAU", "EAU"]) || o.at(c - 2, &["AU", "OU"]))) {
                    add!("KS", "KS");
                }
                current += if o.at(c + 1, &["C", "X"]) { 2 } else { 1 };
            }
            b'Z' => {
                if o.get_at(c + 1) == b'H' {
                    add!("J", "J");
                    current += 2;
                    continue;
                } else if o.at(c + 1, &["ZO", "ZI", "ZA"]) || (o.slavo_germanic() && c > 0 && o.get_at(c - 1) != b'T') {
                    add!("S", "TS");
                } else {
                    add!("S", "S");
                }
                current += if o.get_at(c + 1) == b'Z' { 2 } else { 1 };
            }
            _ => current += 1,
        }
    }
    p.truncate(MAX_LENGTH);
    q.truncate(MAX_LENGTH);
    (p, q)
}
