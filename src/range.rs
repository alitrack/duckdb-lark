//! Strict bounded ASCII parser for `sheetID!A1:BC100` style sheet rectangles.
//!
//! Grammar (all ASCII, case-sensitive):
//!   rect    := sheet "!" cell ":" cell
//!   sheet   := [A-Za-z0-9]{1,64}
//!   cell    := col row
//!   col     := [A-Z]+          (1-based, absolute, <= 16384)
//!   row     := [1-9][0-9]*     (1-based, no leading zeros, <= 10_000_000)
//!
//! The parsed rectangle is one-based and inclusive on both ends. The parser
//! never panics on any input, and error messages never echo the input.

/// Absolute column upper bound (1-based, inclusive).
pub const MAX_COL: usize = 16_384;
/// Absolute row upper bound (1-based, inclusive).
pub const MAX_ROW: usize = 10_000_000;
/// Maximum rectangle width in columns.
pub const MAX_WIDTH: usize = 512;
/// Maximum total number of cells in a rectangle.
pub const MAX_CELLS: usize = 1_000_000;
/// Maximum sheet ID length.
pub const MAX_SHEET_LEN: usize = 64;

/// A one-based, inclusive rectangular range on a single sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Rect {
    pub sheet: String,
    pub left: usize,
    pub right: usize,
    pub top: usize,
    pub bottom: usize,
}

impl Rect {
    /// Width in columns (`right - left + 1`).
    pub fn width(&self) -> usize {
        self.right - self.left + 1
    }

    /// Height in rows (`bottom - top + 1`).
    pub fn height(&self) -> usize {
        self.bottom - self.top + 1
    }

    /// Total number of cells (`width * height`).
    #[cfg(test)]
    pub fn cells(&self) -> usize {
        self.width() * self.height()
    }
}

/// Convert a 1-based column number to its uppercase letter form.
///
/// Panics if `n` is 0 or greater than `MAX_COL` (16384).
pub fn col(n: usize) -> String {
    if n == 0 || n > MAX_COL {
        panic!("col: n out of range 1..=16384");
    }
    let mut s = String::new();
    let mut n = n;
    while n > 0 {
        let rem = (n - 1) % 26;
        s.insert(0, (b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    s
}

/// Parse a strict bounded `sheetID!A1:BC100` rectangle.
///
/// Returns an error (never panics) on any malformed, non-ASCII, reversed,
/// or over-bounded input. Error messages do not echo the input.
pub fn parse(s: &str) -> Result<Rect, String> {
    // Non-ASCII bytes are rejected up front.
    if !s.is_ascii() {
        return Err("non-ascii input".to_string());
    }
    let bytes = s.as_bytes();

    // Split on '!' and ':' without allocating.
    let bang = match bytes.iter().position(|&b| b == b'!') {
        Some(i) => i,
        None => return Err("missing '!'".to_string()),
    };
    let colon = match bytes.iter().position(|&b| b == b':') {
        Some(i) => i,
        None => return Err("missing ':'".to_string()),
    };
    if bang >= colon {
        return Err("malformed rectangle".to_string());
    }

    let sheet = parse_sheet(&s[..bang])?;
    let (left, top) = parse_cell(&s[bang + 1..colon])?;
    let (right, bottom) = parse_cell(&s[colon + 1..])?;

    // Reversed or degenerate rectangles.
    if left > right || top > bottom {
        return Err("reversed range".to_string());
    }

    let width = right - left + 1;
    if width > MAX_WIDTH {
        return Err("width exceeds limit".to_string());
    }
    let height = bottom - top + 1;
    let cells = width
        .checked_mul(height)
        .ok_or_else(|| "cell count overflow".to_string())?;
    if cells > MAX_CELLS {
        return Err("cell count exceeds limit".to_string());
    }

    Ok(Rect {
        sheet,
        left,
        right,
        top,
        bottom,
    })
}

fn parse_sheet(s: &str) -> Result<String, String> {
    if s.is_empty() || s.len() > MAX_SHEET_LEN {
        return Err("invalid sheet id".to_string());
    }
    for &b in s.as_bytes() {
        if !b.is_ascii_alphanumeric() {
            return Err("invalid sheet id".to_string());
        }
    }
    Ok(s.to_string())
}

fn parse_cell(s: &str) -> Result<(usize, usize), String> {
    if s.is_empty() {
        return Err("empty cell".to_string());
    }
    let split = s
        .find(|c: char| c.is_ascii_digit())
        .ok_or_else(|| "invalid cell".to_string())?;
    if split == 0 {
        return Err("missing column letters".to_string());
    }
    let col_part = &s[..split];
    let row_part = &s[split..];
    if !col_part.as_bytes().iter().all(|&b| b.is_ascii_uppercase()) {
        return Err("invalid column letters".to_string());
    }
    if col_part.len() > 3 {
        // More than 3 letters cannot reach 16384 (XFD = 16384).
        return Err("column out of range".to_string());
    }
    let col = col_value(col_part);
    if col > MAX_COL {
        return Err("column out of range".to_string());
    }
    let row = parse_row(row_part)?;
    Ok((col, row))
}

/// Value of an uppercase column letter string (1-based).
///
/// Callers must have verified the string is 1..=3 uppercase letters; the
/// maximum possible value (XFD = 16384) fits comfortably in a usize.
fn col_value(s: &str) -> usize {
    let mut v: usize = 0;
    for &b in s.as_bytes() {
        v = v * 26 + (b - b'A' + 1) as usize;
    }
    v
}

fn parse_row(s: &str) -> Result<usize, String> {
    if s.is_empty() || s.len() > 8 {
        // 10_000_000 is 8 digits; anything longer overflows the bound.
        return Err("row out of range".to_string());
    }
    if s.as_bytes()[0] == b'0' {
        return Err("row has leading zero".to_string());
    }
    let mut v: usize = 0;
    for &b in s.as_bytes() {
        if !b.is_ascii_digit() {
            return Err("invalid row digits".to_string());
        }
        v = v
            .checked_mul(10)
            .and_then(|v| v.checked_add((b - b'0') as usize))
            .ok_or_else(|| "row overflow".to_string())?;
        if v > MAX_ROW {
            return Err("row out of range".to_string());
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn col_roundtrip() {
        assert_eq!(col(1), "A");
        assert_eq!(col(26), "Z");
        assert_eq!(col(27), "AA");
        assert_eq!(col(52), "AZ");
        assert_eq!(col(53), "BA");
        assert_eq!(col(702), "ZZ");
        assert_eq!(col(703), "AAA");
        assert_eq!(col(16384), "XFD");
    }

    #[test]
    #[should_panic]
    fn col_zero_panics() {
        let _ = col(0);
    }

    #[test]
    #[should_panic]
    fn col_above_max_panics() {
        let _ = col(16385);
    }

    #[test]
    fn parse_valid() {
        let r = parse("Sheet1!A1:BC100").unwrap();
        assert_eq!(
            r,
            Rect {
                sheet: "Sheet1".to_string(),
                left: 1,
                right: 55,
                top: 1,
                bottom: 100,
            }
        );
        assert_eq!(r.width(), 55);
        assert_eq!(r.height(), 100);
        assert_eq!(r.cells(), 5500);
    }

    #[test]
    fn parse_single_cell() {
        let r = parse("s!A1:A1").unwrap();
        assert_eq!(
            r,
            Rect {
                sheet: "s".to_string(),
                left: 1,
                right: 1,
                top: 1,
                bottom: 1,
            }
        );
        assert_eq!(r.cells(), 1);
    }

    #[test]
    fn parse_max_bounds() {
        // 512 wide (A..SR) x 1953 high = 999936 <= 1_000_000.
        let r = parse("s!A1:SR1953").unwrap();
        assert_eq!(r.width(), 512);
        assert_eq!(r.cells(), 512 * 1953);
        assert!(r.cells() <= MAX_CELLS);
    }

    #[test]
    fn parse_max_row_and_col() {
        // Max row and max col in a 1-cell-wide range.
        let r = parse("s!XFD10000000:XFD10000000").unwrap();
        assert_eq!(r.left, 16384);
        assert_eq!(r.right, 16384);
        assert_eq!(r.top, 10_000_000);
        assert_eq!(r.bottom, 10_000_000);
        // width 16384 > 512 -> rejected.
        assert!(parse("s!A10000000:XFD10000000").is_err());
    }

    #[test]
    fn parse_rejects_reversed() {
        assert!(parse("s!B1:A1").is_err());
        assert!(parse("s!A2:A1").is_err());
    }

    #[test]
    fn parse_rejects_width() {
        // 513 columns wide (A..SS).
        assert!(parse("s!A1:SS1").is_err());
    }

    #[test]
    fn parse_rejects_cell_count() {
        // 512 x 1954 = 1_000_448 > 1_000_000.
        assert!(parse("s!A1:SR1954").is_err());
    }

    #[test]
    fn parse_rejects_row_overflow() {
        assert!(parse("s!A10000001:Z10000001").is_err());
        assert!(parse("s!A99999999:Z99999999").is_err());
        assert!(parse("s!A10000000000000000000:Z1").is_err());
    }

    #[test]
    fn parse_rejects_leading_zero_row() {
        assert!(parse("s!A01:Z01").is_err());
        assert!(parse("s!A0:Z0").is_err());
    }

    #[test]
    fn parse_rejects_lowercase_cols() {
        assert!(parse("s!a1:z1").is_err());
        assert!(parse("s!A1:z1").is_err());
    }

    #[test]
    fn parse_rejects_non_ascii() {
        assert!(parse("shéet!A1:B2").is_err());
        assert!(parse("s!A1:B2é").is_err());
        assert!(parse("s!A1:é2").is_err());
    }

    #[test]
    fn parse_rejects_bad_sheet() {
        assert!(parse("!A1:B2").is_err());
        assert!(parse("s_1!A1:B2").is_err());
        assert!(parse("s 1!A1:B2").is_err());
        assert!(parse("s-1!A1:B2").is_err());
        assert!(parse(&format!("{}!A1:B2", "a".repeat(65))).is_err());
    }

    #[test]
    fn parse_rejects_missing_separators() {
        assert!(parse("A1:B2").is_err());
        assert!(parse("s!A1B2").is_err());
        assert!(parse("s!A1:B2:").is_err());
        assert!(parse("s!A1").is_err());
        assert!(parse("s!A1:B").is_err());
        assert!(parse("s!1:B2").is_err());
        assert!(parse("s!!A1:B2").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn parse_rejects_column_overflow() {
        // 4 letters is always > 16384.
        assert!(parse("s!AAAA:BBBB").is_err());
        // XFE = 16385 > 16384.
        assert!(parse("s!XFE:Z1").is_err());
    }

    #[test]
    fn parse_rejects_garbage_in_cell() {
        assert!(parse("s!A1:B2C").is_err());
        assert!(parse("s!A1:B2-").is_err());
        assert!(parse("s!A1:-B2").is_err());
        assert!(parse("s!A1:B2 ").is_err());
        assert!(parse(" s!A1:B2").is_err());
    }

    #[test]
    fn errors_do_not_echo_input() {
        let needle = "A1:B2";
        for bad in [
            "s!a1:b2",
            "s!A01:B01",
            "s!B1:A1",
            "s!A1:SS1",
            "s!A1:SR1954",
            "s!A10000001:Z10000001",
            "s!AAAA:BBBB",
            "s!A1:B2C",
            "s!A1:B2 ",
            "shéet!A1:B2",
            "s!A1",
            "A1:B2",
        ] {
            let err = parse(bad).unwrap_err();
            assert!(!err.contains(needle), "error {err:?} echoes input fragment");
            assert!(!err.contains(bad), "error {err:?} echoes full input");
        }
    }

    #[test]
    fn parse_accepts_alnum_sheet_with_digits() {
        let r = parse("Sheet2!A1:B2").unwrap();
        assert_eq!(r.sheet, "Sheet2");
        let r = parse("0!A1:B2").unwrap();
        assert_eq!(r.sheet, "0");
    }

    #[test]
    fn parse_accepts_max_sheet_len() {
        let sheet = "a".repeat(64);
        let r = parse(&format!("{}!A1:B2", sheet)).unwrap();
        assert_eq!(r.sheet.len(), 64);
    }
}
