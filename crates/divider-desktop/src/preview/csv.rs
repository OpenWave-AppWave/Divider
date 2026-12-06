//! CSV and TSV tables (spec 022 data-model.md "CSV", research R7): the
//! encoding (BOM, UTF-8, else Mozilla's detector), the delimiter sniffed
//! from the first records, RFC 4180 parsing with `csv-core` into one buffer
//! of unescaped cells plus offsets, limits, view-only sorting and widths.

use std::cmp::Ordering as Cmp;
use std::sync::atomic::{AtomicBool, Ordering};

use csv_core::{ReadFieldResult, ReaderBuilder};

pub const MAX_ROWS: u32 = 1_000_000;
pub const MAX_COLUMNS: u32 = 1_000;
/// Characters shown per cell (copy gives all).
pub const CELL_SHOWN: usize = 10_000;
/// Records looked at by `sniff`.
const SNIFF_RECORDS: usize = 64;
const SNIFF_BYTES: usize = 64 * 1024;
const CANCEL_EVERY: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Legacy(&'static encoding_rs::Encoding),
}

impl Encoding {
    pub fn label(self) -> String {
        match self {
            Encoding::Utf8 => "UTF-8".into(),
            Encoding::Utf8Bom => "UTF-8 (BOM)".into(),
            Encoding::Utf16Le => "UTF-16 LE".into(),
            Encoding::Utf16Be => "UTF-16 BE".into(),
            Encoding::Legacy(e) => e.name().to_owned(),
        }
    }
}

/// The encoding menu after the detected one.
pub fn menu() -> Vec<Encoding> {
    vec![
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Legacy(encoding_rs::WINDOWS_1250),
        Encoding::Legacy(encoding_rs::WINDOWS_1252),
        Encoding::Legacy(encoding_rs::ISO_8859_2),
    ]
}

/// BOM → UTF-8/UTF-16; valid UTF-8 → UTF-8; else a legacy guess.
pub fn detect_encoding(bytes: &[u8]) -> Encoding {
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        return Encoding::Utf8Bom;
    }
    if bytes.starts_with(b"\xFF\xFE") {
        return Encoding::Utf16Le;
    }
    if bytes.starts_with(b"\xFE\xFF") {
        return Encoding::Utf16Be;
    }
    if std::str::from_utf8(bytes).is_ok() {
        return Encoding::Utf8;
    }
    let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    d.feed(bytes, true);
    let e = d.guess(None, chardetng::Utf8Detection::Allow);
    if e == encoding_rs::UTF_8 {
        Encoding::Utf8
    } else {
        Encoding::Legacy(e)
    }
}

/// The text in `enc` (BOM removed, bad bytes replaced).
pub fn decode(bytes: &[u8], enc: Encoding) -> String {
    let e = match enc {
        Encoding::Utf8 | Encoding::Utf8Bom => encoding_rs::UTF_8,
        Encoding::Utf16Le => encoding_rs::UTF_16LE,
        Encoding::Utf16Be => encoding_rs::UTF_16BE,
        Encoding::Legacy(e) => e,
    };
    // `decode` sniffs and strips a BOM; without one it uses `e`.
    e.decode(bytes).0.into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delimiter {
    Comma,
    Semicolon,
    Tab,
    Pipe,
}

impl Delimiter {
    pub const ALL: [Delimiter; 4] = [
        Delimiter::Comma,
        Delimiter::Semicolon,
        Delimiter::Tab,
        Delimiter::Pipe,
    ];

    pub fn byte(self) -> u8 {
        match self {
            Delimiter::Comma => b',',
            Delimiter::Semicolon => b';',
            Delimiter::Tab => b'\t',
            Delimiter::Pipe => b'|',
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Delimiter::Comma => "Comma",
            Delimiter::Semicolon => "Semicolon",
            Delimiter::Tab => "Tab",
            Delimiter::Pipe => "Pipe",
        }
    }
}

/// Fields per record of the first records, quote-aware.
fn counts(text: &[u8], d: u8) -> Vec<usize> {
    let mut out = Vec::new();
    let (mut fields, mut quoted, mut any) = (1usize, false, false);
    let mut i = 0;
    while i < text.len() && out.len() < SNIFF_RECORDS {
        let c = text[i];
        match c {
            b'"' => quoted = !quoted,
            b'\r' | b'\n' if !quoted => {
                if any {
                    out.push(fields);
                }
                (fields, any) = (1, false);
                if c == b'\r' && text.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            _ if c == d && !quoted => {
                fields += 1;
                any = true;
            }
            _ => any = true,
        }
        i += 1;
    }
    if any && out.len() < SNIFF_RECORDS {
        out.push(fields);
    }
    out
}

/// The delimiter of `text`: the candidate whose most common field count
/// (above one) covers most records; ties go to `,` `;` tab `|`. TSV files
/// are tab-separated; nothing with more than one field → comma.
pub fn sniff(text: &str, tsv: bool) -> Delimiter {
    if tsv {
        return Delimiter::Tab;
    }
    let head = &text.as_bytes()[..text.len().min(SNIFF_BYTES)];
    let mut best = (0usize, Delimiter::Comma);
    for d in Delimiter::ALL {
        let c = counts(head, d.byte());
        let mut freq: Vec<(usize, usize)> = Vec::new();
        for n in c.iter().copied().filter(|n| *n > 1) {
            match freq.iter_mut().find(|(k, _)| *k == n) {
                Some((_, f)) => *f += 1,
                None => freq.push((n, 1)),
            }
        }
        let score = freq.iter().map(|(_, f)| *f).max().unwrap_or(0);
        if score > best.0 {
            best = (score, d);
        }
    }
    best.1
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Truncation {
    pub rows: bool,
    pub columns: bool,
    /// Cells longer than `CELL_SHOWN` characters.
    pub cells: u32,
}

/// A parsed table: every cell's unescaped text in one buffer.
#[derive(Debug, Default)]
pub struct Table {
    data: String,
    /// End offset of each field in `data`.
    ends: Vec<u32>,
    /// Index into `ends` of each record's first field, plus a final entry.
    records: Vec<u32>,
    pub columns: u32,
    pub truncated: Truncation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl Table {
    pub fn rows(&self) -> u32 {
        self.records.len().saturating_sub(1) as u32
    }

    /// The full text of a cell ("" past a ragged row's end).
    pub fn cell(&self, row: u32, col: u32) -> &str {
        let (Some(&a), Some(&b)) = (
            self.records.get(row as usize),
            self.records.get(row as usize + 1),
        ) else {
            return "";
        };
        let i = a + col;
        if i >= b {
            return "";
        }
        let start = if i == 0 {
            0
        } else {
            self.ends[i as usize - 1] as usize
        };
        &self.data[start..self.ends[i as usize] as usize]
    }
}

/// A cell as shown: at most `CELL_SHOWN` characters, one line.
pub fn shown(cell: &str) -> std::borrow::Cow<'_, str> {
    let cut = cell
        .char_indices()
        .nth(CELL_SHOWN)
        .map_or(cell, |(i, _)| &cell[..i]);
    if cut.contains(['\n', '\r']) || cut.len() < cell.len() {
        let mut s = cut.replace(['\r', '\n'], " ");
        if cut.len() < cell.len() {
            s.push('…');
        }
        std::borrow::Cow::Owned(s)
    } else {
        std::borrow::Cow::Borrowed(cut)
    }
}

/// Parses `text` (RFC 4180, ragged rows kept) within the limits; checks
/// `cancel` every 64 KiB.
pub fn parse(text: &str, d: Delimiter, cancel: &AtomicBool) -> Result<Table, Cancelled> {
    let mut rdr = ReaderBuilder::new().delimiter(d.byte()).build();
    let input = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(input.len());
    let mut t = Table {
        records: vec![0],
        ..Table::default()
    };
    let (mut pos, mut field_start, mut in_record) = (0usize, 0usize, 0u32);
    let mut next_check = CANCEL_EVERY;
    let mut buf_len = out.len();
    out.resize(input.len().max(64), 0);
    loop {
        if pos >= next_check {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled);
            }
            next_check = pos + CANCEL_EVERY;
        }
        let (res, nin, nout) = rdr.read_field(&input[pos..], &mut out[buf_len..]);
        pos += nin;
        buf_len += nout;
        match res {
            ReadFieldResult::InputEmpty => {
                if pos >= input.len() {
                    // Flush the last field of a file without a final newline.
                    let (res, _, nout) = rdr.read_field(&[], &mut out[buf_len..]);
                    buf_len += nout;
                    match res {
                        ReadFieldResult::Field { .. } => {
                            push_field(
                                &mut t,
                                &mut out,
                                &mut buf_len,
                                field_start,
                                &mut in_record,
                                true,
                            );
                        }
                        ReadFieldResult::OutputFull => {
                            let n = out.len();
                            out.resize(n * 2, 0);
                            continue;
                        }
                        _ => {}
                    }
                    break;
                }
            }
            ReadFieldResult::OutputFull => {
                let n = out.len();
                out.resize(n * 2, 0);
            }
            ReadFieldResult::Field { record_end } => {
                push_field(
                    &mut t,
                    &mut out,
                    &mut buf_len,
                    field_start,
                    &mut in_record,
                    record_end,
                );
                field_start = buf_len;
                if t.rows() >= MAX_ROWS && record_end {
                    t.truncated.rows = pos < input.len();
                    break;
                }
            }
            ReadFieldResult::End => break,
        }
    }
    out.truncate(buf_len);
    t.data = match String::from_utf8(out) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    Ok(t)
}

/// Records a field ending at `buf_len` (or drops it past the column
/// limit); ends the record when `record_end`. A record that is one empty
/// field (a blank line) is skipped.
fn push_field(
    t: &mut Table,
    out: &[u8],
    buf_len: &mut usize,
    field_start: usize,
    in_record: &mut u32,
    record_end: bool,
) {
    if *in_record < MAX_COLUMNS {
        let len = *buf_len - field_start;
        if len > CELL_SHOWN
            && std::str::from_utf8(&out[field_start..*buf_len]).map_or(0, |s| s.chars().count())
                > CELL_SHOWN
        {
            t.truncated.cells += 1;
        }
        t.ends.push(*buf_len as u32);
        *in_record += 1;
    } else {
        t.truncated.columns = true;
        *buf_len = field_start;
    }
    if record_end {
        let first = *t.records.last().expect("sentinel") as usize;
        let blank = *in_record == 1
            && t.ends[first] as usize
                == if first == 0 {
                    0
                } else {
                    t.ends[first - 1] as usize
                };
        if blank {
            t.ends.truncate(first);
        } else {
            t.columns = t.columns.max(*in_record);
            t.records.push(t.ends.len() as u32);
        }
        *in_record = 0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

/// A number as written in a cell: `-`/`+`, digits, one decimal point
/// (`,` only for semicolon files, where Excel writes decimal commas).
fn number(cell: &str, comma_decimal: bool) -> Option<f64> {
    let s = cell.trim();
    if s.is_empty() || s.len() > 64 {
        return None;
    }
    let mut seen_point = false;
    let mut digits = false;
    let mut norm = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        match c {
            '-' | '+' if i == 0 => norm.push(c),
            '0'..='9' => {
                digits = true;
                norm.push(c);
            }
            '.' if !seen_point => {
                seen_point = true;
                norm.push('.');
            }
            ',' if comma_decimal && !seen_point => {
                seen_point = true;
                norm.push('.');
            }
            _ => return None,
        }
    }
    if !digits {
        return None;
    }
    norm.parse().ok()
}

enum Key {
    Num(f64),
    Text(String),
}

/// Rows in sorted order (a permutation of data rows; the header row stays
/// out of it). Numbers before text, numbers compared numerically, text
/// case-insensitively; stable; descending is the reverse order.
pub fn sort(table: &Table, col: u32, dir: SortDir, header: bool, d: Delimiter) -> Vec<u32> {
    let first = u32::from(header).min(table.rows());
    let comma = d == Delimiter::Semicolon;
    let keys: Vec<Key> = (first..table.rows())
        .map(|r| {
            let c = table.cell(r, col);
            match number(c, comma) {
                Some(n) => Key::Num(n),
                None => Key::Text(c.to_lowercase()),
            }
        })
        .collect();
    let mut idx: Vec<u32> = (0..keys.len() as u32).collect();
    let cmp = |a: &u32, b: &u32| -> Cmp {
        match (&keys[*a as usize], &keys[*b as usize]) {
            (Key::Num(x), Key::Num(y)) => x.partial_cmp(y).unwrap_or(Cmp::Equal),
            (Key::Num(_), Key::Text(_)) => Cmp::Less,
            (Key::Text(_), Key::Num(_)) => Cmp::Greater,
            (Key::Text(x), Key::Text(y)) => x.cmp(y),
        }
    };
    match dir {
        SortDir::Asc => idx.sort_by(cmp),
        SortDir::Desc => idx.sort_by(|a, b| cmp(b, a)),
    }
    idx.into_iter().map(|i| i + first).collect()
}

/// Widths in characters from the header and the first `sample` rows,
/// clamped to 4–60.
pub fn column_widths(table: &Table, sample: u32) -> Vec<u32> {
    (0..table.columns)
        .map(|c| {
            (0..table.rows().min(sample + 1))
                .map(|r| table.cell(r, c).chars().take(61).count() as u32)
                .max()
                .unwrap_or(0)
                .clamp(4, 60)
        })
        .collect()
}

/// A, B, … Z, AA, AB, …
pub fn column_name(i: u32) -> String {
    let mut n = i as u64 + 1;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'A' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str, d: Delimiter) -> Table {
        parse(text, d, &AtomicBool::new(false)).unwrap()
    }

    fn row(t: &Table, r: u32) -> Vec<&str> {
        (0..t.columns).map(|c| t.cell(r, c)).collect()
    }

    #[test]
    fn rfc4180_quoting() {
        let t = p(
            "name,note\r\n\"Smith, J\",\"said \"\"hi\"\"\"\r\nx,\"two\nlines\"\r\n",
            Delimiter::Comma,
        );
        assert_eq!(t.rows(), 3);
        assert_eq!(row(&t, 1), ["Smith, J", "said \"hi\""]);
        assert_eq!(row(&t, 2), ["x", "two\nlines"]);
        assert_eq!(shown(t.cell(2, 1)), "two lines");
    }

    #[test]
    fn ragged_rows_blank_lines_and_no_final_newline() {
        let t = p("a,b\n1\n\n1,2,3", Delimiter::Comma);
        assert_eq!(t.rows(), 3);
        assert_eq!(t.columns, 3);
        assert_eq!(row(&t, 1), ["1", "", ""]);
        assert_eq!(row(&t, 2), ["1", "2", "3"]);
        let single = p("only\nvalues\n", Delimiter::Comma);
        assert_eq!((single.rows(), single.columns), (2, 1));
        assert_eq!(p("", Delimiter::Comma).rows(), 0);
    }

    #[test]
    fn windows_1250_excel_export() {
        let text = "Nazwa;Kwota\r\nZażółć gęślą jaźń;1,5\r\n";
        let (bytes, _, _) = encoding_rs::WINDOWS_1250.encode(text);
        let enc = detect_encoding(&bytes);
        assert_eq!(enc, Encoding::Legacy(encoding_rs::WINDOWS_1250));
        let decoded = decode(&bytes, enc);
        assert_eq!(decoded, text);
        assert_eq!(sniff(&decoded, false), Delimiter::Semicolon);
        let t = p(&decoded, Delimiter::Semicolon);
        assert_eq!(t.cell(1, 0), "Zażółć gęślą jaźń");
    }

    #[test]
    fn boms_and_utf16() {
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(b"a,b\n");
        assert_eq!(detect_encoding(&b), Encoding::Utf8Bom);
        assert_eq!(decode(&b, Encoding::Utf8Bom), "a,b\n");
        let mut u = vec![0xFF, 0xFE];
        for c in "x;y\n".encode_utf16() {
            u.extend_from_slice(&c.to_le_bytes());
        }
        assert_eq!(detect_encoding(&u), Encoding::Utf16Le);
        assert_eq!(decode(&u, Encoding::Utf16Le), "x;y\n");
        assert_eq!(detect_encoding("zażółć".as_bytes()), Encoding::Utf8);
    }

    #[test]
    fn delimiter_sniffing() {
        assert_eq!(sniff("a,b,c\n1,2,3\n", false), Delimiter::Comma);
        assert_eq!(sniff("a;b\n\"1,5\";2\n3;4\n", false), Delimiter::Semicolon);
        assert_eq!(sniff("a\tb\n1\t2\n", false), Delimiter::Tab);
        assert_eq!(sniff("a|b|c\n1|2|3\n", false), Delimiter::Pipe);
        assert_eq!(sniff("a,b\n1,2\n", true), Delimiter::Tab);
        assert_eq!(sniff("one\ntwo\n", false), Delimiter::Comma);
    }

    #[test]
    fn limits_and_cancel() {
        let mut text = String::from("a\n");
        for i in 0..(MAX_ROWS + 1) {
            text.push_str(&i.to_string());
            text.push('\n');
        }
        let t = p(&text, Delimiter::Comma);
        assert_eq!(t.rows(), MAX_ROWS);
        assert!(t.truncated.rows);
        let wide = format!("{}\n", vec!["x"; 1005].join(","));
        let t = p(&wide, Delimiter::Comma);
        assert_eq!(t.columns, MAX_COLUMNS);
        assert!(t.truncated.columns);
        let long = format!("{}\n", "y".repeat(CELL_SHOWN + 5));
        let t = p(&long, Delimiter::Comma);
        assert_eq!(t.truncated.cells, 1);
        assert_eq!(shown(t.cell(0, 0)).chars().count(), CELL_SHOWN + 1);
        assert_eq!(
            parse(&text, Delimiter::Comma, &AtomicBool::new(true)).unwrap_err(),
            Cancelled
        );
    }

    #[test]
    fn sorting() {
        let t = p("v\n10\nb\n-2.5\nA\n3\n", Delimiter::Comma);
        let asc: Vec<&str> = sort(&t, 0, SortDir::Asc, true, Delimiter::Comma)
            .into_iter()
            .map(|r| t.cell(r, 0))
            .collect();
        assert_eq!(asc, ["-2.5", "3", "10", "A", "b"]);
        let desc: Vec<&str> = sort(&t, 0, SortDir::Desc, true, Delimiter::Comma)
            .into_iter()
            .map(|r| t.cell(r, 0))
            .collect();
        assert_eq!(desc, ["b", "A", "10", "3", "-2.5"]);
        let semi = p("x\n1,5\n1,25\n", Delimiter::Semicolon);
        assert_eq!(
            sort(&semi, 0, SortDir::Asc, true, Delimiter::Semicolon),
            vec![2, 1]
        );
        // With commas as delimiters "1,5" cannot be a cell, but text sorts as text.
        assert_eq!(number("1,5", false), None);
        let stable = p("k,v\n1,a\n1,b\n1,c\n", Delimiter::Comma);
        assert_eq!(
            sort(&stable, 0, SortDir::Asc, true, Delimiter::Comma),
            vec![1, 2, 3]
        );
        assert_eq!(
            sort(&stable, 0, SortDir::Asc, false, Delimiter::Comma)[0],
            1
        );
    }

    #[test]
    fn names_and_widths() {
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(27), "AB");
        assert_eq!(column_name(701), "ZZ");
        assert_eq!(column_name(702), "AAA");
        let t = p(
            "id,description\n1,a much longer cell text here\n",
            Delimiter::Comma,
        );
        assert_eq!(column_widths(&t, 200), vec![4, 28]);
    }
}
