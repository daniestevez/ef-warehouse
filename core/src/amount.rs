//! Quantities as people read and write them.

/// What one kg of a bulk material is in the chain's base units.
pub const KG: u64 = 1_000_000_000;

/// The base units in one kg or piece of something with this many decimals.
pub fn units(decimals: u8) -> u64 {
    10u64.pow(u32::from(decimals))
}

/// A quantity of base units: "54", "0.05", "4,198.4".
pub fn quantity(n: u64, decimals: u8) -> String {
    let q = n as f64 / units(decimals) as f64;
    match decimals {
        0 => grouped(q, 0),
        _ if q >= 100.0 => grouped(q, 1),
        _ => grouped(q, 3),
    }
}

/// A volume in nano-m³, in m³.
pub fn volume(nano: u64) -> String {
    let v = nano as f64 / 1e9;
    if nano > 0 && v < 0.005 {
        return "<0.01".to_owned();
    }
    grouped(v, if v >= 100.0 { 1 } else { 2 })
}

/// With thousands separators, and at most `places` decimals.
fn grouped(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    let (whole, part) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out.push('.');
        out.push_str(part);
    }
    out
}

/// `part` as a percentage of `whole`.
pub fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 / whole as f64 * 100.0
    }
}

/// `part` as a percentage of `whole`: "<0.1%", "0.4%", "12%".
pub fn share(part: u64, whole: u64) -> String {
    match percent(part, whole) {
        _ if part == 0 => "0%".to_owned(),
        p if p < 0.05 => "<0.1%".to_owned(),
        // 0.95 and more would be written "1.0%".
        p if p < 0.95 => format!("{p:.1}%"),
        p => format!("{p:.0}%"),
    }
}

/// A quantity as written by someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amount {
    /// In base units.
    pub quantity: u64,
    /// How far it may be from what there is and still mean all of it:
    /// quantities are shown rounded.
    pub rounding: u64,
}

impl Amount {
    /// Reads "792.6" or "4,198.4", for something with `decimals`.
    pub fn parse(text: &str, decimals: u8) -> Option<Self> {
        let text = text.trim().replace(',', "");
        let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
        let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
        if (whole.is_empty() && part.is_empty()) || !digits(whole) || !digits(part) {
            return None;
        }
        let part = part.trim_end_matches('0');
        let places = u8::try_from(part.len()).ok()?;
        let step = units(decimals.checked_sub(places)?);
        let n: u64 = format!("0{whole}{part}").parse().ok()?;
        Some(Self {
            quantity: n.checked_mul(step)?,
            rounding: step / 2,
        })
    }

    /// The quantity to take where there is `all`.
    pub fn of(self, all: u64) -> u64 {
        if all.abs_diff(self.quantity) <= self.rounding {
            all
        } else {
            self.quantity.min(all)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_amounts() {
        let read = |s, d| Amount::parse(s, d).map(|a| (a.quantity, a.rounding));
        assert_eq!(read("792.6", 9), Some((792_600_000_000, 50_000_000)));
        assert_eq!(read("4,198.40", 9), Some((4_198_400_000_000, 50_000_000)));
        assert_eq!(read(".05", 9), Some((50_000_000, 5_000_000)));
        assert_eq!(read(" 54 ", 0), Some((54, 0)));
        assert_eq!(read("54.0", 0), Some((54, 0)));
        for (s, d) in [
            ("1.5", 0),
            ("", 9),
            (".", 9),
            ("-1", 9),
            ("1e3", 9),
            ("1.2.3", 9),
        ] {
            assert_eq!(read(s, d), None, "{s}");
        }
        assert_eq!(read("99999999999999", 9), None);
    }

    #[test]
    fn takes_all_when_rounded() {
        let all = 792 * KG + 648_600_000;
        let take = |s: &str| Amount::parse(s, 9).unwrap().of(all);
        assert_eq!(take("792.6"), all);
        assert_eq!(take("793"), all);
        assert_eq!(take("900"), all);
        assert_eq!(take("792.5"), 792 * KG + KG / 2);
        // What is shown means all there is.
        for all in [
            1,
            5_000_000,
            12_345_678_912,
            123_456_789_123,
            4_198_449_999_999,
        ] {
            assert_eq!(Amount::parse(&quantity(all, 9), 9).unwrap().of(all), all);
        }
    }

    #[test]
    fn writes_shares() {
        let shares = [0, 4, 5, 94, 99, 1249, 10_000].map(|n| share(n, 10_000));
        let expected = ["0%", "<0.1%", "0.1%", "0.9%", "1%", "12%", "100%"];
        assert_eq!(shares, expected);
        assert_eq!(share(0, 0), "0%");
    }

    #[test]
    fn writes_amounts() {
        assert_eq!(quantity(1234, 0), "1,234");
        assert_eq!(quantity(4_198_449_999_999, 9), "4,198.4");
        assert_eq!(quantity(50_000_000, 9), "0.05");
        assert_eq!(volume(2_080_800_000_000), "2,080.8");
        assert_eq!((volume(0), volume(1)), ("0".into(), "<0.01".into()));
    }
}
