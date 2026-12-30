//! Writes results into files, row by row, so that a large result needs no memory.

use anyhow::{Context, Result};
use ferrit_driver::{Column, Row};
use rust_xlsxwriter::{Format as Style, Workbook};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Csv,
    /// For Excel in countries that write a comma in numbers.
    CsvSemicolon,
    Excel,
    Json,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Exported {
    pub rows: u64,
    /// Values that were longer than a cell of Excel can be.
    pub shortened: u64,
}

/// Limits of the xlsx format.
const SHEET_ROWS: u32 = 1_048_576;
const CELL_UNITS: usize = 32_767;

enum Target {
    Csv { file: BufWriter<File>, separator: char },
    Json { file: BufWriter<File>, keys: Vec<String> },
    Excel { book: Box<Workbook>, sheets: usize, next: u32 },
}

pub struct Writer<'a> {
    columns: &'a [Column],
    target: Target,
    done: Exported,
}

/// Writes into a neighbouring file first, so a failure leaves neither half a file nor
/// a damaged old one.
pub fn write(
    path: &Path,
    format: Format,
    columns: &[Column],
    fill: impl FnOnce(&mut Writer) -> Result<()>,
) -> Result<Exported> {
    let mut part = OsString::from(path);
    part.push(".part");
    let part = Path::new(&part);
    let result = (|| {
        let mut writer = Writer::new(part, format, columns)?;
        fill(&mut writer)?;
        writer.finish(part)
    })();
    let result = result.and_then(|done| {
        std::fs::rename(part, path).with_context(|| format!("cannot replace {}, is it open?", path.display()))?;
        Ok(done)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

fn csv_value(value: Option<&str>, separator: char) -> String {
    match value {
        None => String::new(),
        // Different from NULL
        Some("") => "\"\"".into(),
        Some(text) if text.contains([separator, '"', '\n', '\r']) => format!("\"{}\"", text.replace('"', "\"\"")),
        Some(text) => text.into(),
    }
}

/// The text of a number that JSON understands as it is.
fn json_number(text: &str) -> bool {
    serde_json::from_str::<serde_json::Number>(text).is_ok()
}

/// Excel keeps 15 digits. Longer numbers, such as those of accounts, stay texts.
fn excel_number(text: &str) -> Option<f64> {
    let digits = text.trim_start_matches(['-', '0', '.']).chars().filter(char::is_ascii_digit).count();
    text.parse::<f64>().ok().filter(|number| number.is_finite() && digits <= 15)
}

/// Cuts a text at a number of UTF-16 units.
fn cut(text: &str, units: usize) -> &str {
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        seen += c.len_utf16();
        if seen > units {
            return &text[..at];
        }
    }
    text
}

impl<'a> Writer<'a> {
    fn new(path: &Path, format: Format, columns: &'a [Column]) -> Result<Self> {
        let create = || {
            let file = File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
            anyhow::Ok(BufWriter::new(file))
        };
        let target = match format {
            Format::Csv | Format::CsvSemicolon => {
                let separator = if format == Format::Csv { ',' } else { ';' };
                let mut file = create()?;
                let names: Vec<_> = columns.iter().map(|c| csv_value(Some(&c.name), separator)).collect();
                // Excel recognizes UTF-8 only with this mark
                write!(file, "\u{feff}{}\r\n", names.join(&separator.to_string()))?;
                Target::Csv { file, separator }
            }
            Format::Json => {
                // Two columns with one name would overwrite each other
                let mut used = HashSet::new();
                let mut keys = Vec::new();
                for column in columns {
                    let mut key = column.name.clone();
                    let mut count = 1;
                    while !used.insert(key.clone()) {
                        count += 1;
                        key = format!("{}_{count}", column.name);
                    }
                    keys.push(serde_json::to_string(&key)?);
                }
                let mut file = create()?;
                write!(file, "[")?;
                Target::Json { file, keys }
            }
            Format::Excel => Target::Excel { book: Box::new(Workbook::new()), sheets: 0, next: SHEET_ROWS },
        };
        Ok(Self { columns, target, done: Exported::default() })
    }

    pub fn rows(&mut self, rows: &[Row]) -> Result<()> {
        for row in rows {
            self.row(row)?;
            self.done.rows += 1;
        }
        Ok(())
    }

    fn row(&mut self, row: &Row) -> Result<()> {
        match &mut self.target {
            Target::Csv { file, separator } => {
                let values: Vec<_> = row.iter().map(|value| csv_value(value.as_deref(), *separator)).collect();
                write!(file, "{}\r\n", values.join(&separator.to_string()))?;
            }
            Target::Json { file, keys } => {
                write!(file, "{}\n  {{", if self.done.rows == 0 { "" } else { "," })?;
                for (i, (key, value)) in keys.iter().zip(row).enumerate() {
                    write!(file, "{}{key}: ", if i == 0 { "" } else { ", " })?;
                    match value {
                        None => write!(file, "null")?,
                        Some(text) if self.columns[i].numeric && json_number(text) => write!(file, "{text}")?,
                        Some(text) => serde_json::to_writer(&mut *file, text)?,
                    }
                }
                write!(file, "}}")?;
            }
            Target::Excel { book, sheets, next } => {
                if *next == SHEET_ROWS {
                    add_sheet(book, sheets, self.columns)?;
                    *next = 1;
                }
                let sheet = book.worksheet_from_index(*sheets - 1)?;
                for (i, value) in row.iter().enumerate() {
                    let Some(text) = value else { continue };
                    match excel_number(text).filter(|_| self.columns[i].numeric) {
                        Some(number) => sheet.write_number(*next, i as u16, number)?,
                        None => {
                            let short = cut(text, CELL_UNITS);
                            self.done.shortened += u64::from(short.len() < text.len());
                            sheet.write_string(*next, i as u16, short)?
                        }
                    };
                }
                *next += 1;
            }
        }
        Ok(())
    }

    fn finish(self, path: &Path) -> Result<Exported> {
        match self.target {
            Target::Csv { mut file, .. } => file.flush()?,
            Target::Json { mut file, .. } => {
                writeln!(file, "\n]")?;
                file.flush()?;
            }
            Target::Excel { mut book, mut sheets, .. } => {
                if sheets == 0 {
                    add_sheet(&mut book, &mut sheets, self.columns)?;
                }
                book.save(path).with_context(|| format!("cannot write {}", path.display()))?;
            }
        }
        Ok(self.done)
    }
}

/// A result that is too long for one sheet goes on in the next.
fn add_sheet(book: &mut Workbook, sheets: &mut usize, columns: &[Column]) -> Result<()> {
    let sheet = book.add_worksheet_with_constant_memory()?;
    sheet.set_freeze_panes(1, 0)?;
    let bold = Style::new().set_bold();
    for (i, column) in columns.iter().enumerate() {
        let i = u16::try_from(i).context("too many columns for Excel")?;
        sheet.write_string_with_format(0, i, cut(&column.name, CELL_UNITS), &bold)?;
    }
    *sheets += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export(name: &str, format: Format) -> (Exported, Vec<u8>) {
        let column = |name: &str, numeric| Column { name: name.into(), type_name: String::new(), numeric };
        let columns = [column("id", true), column("te;xt", false), column("id", true)];
        let row = |values: [Option<&str>; 3]| values.map(|v| v.map(String::from)).to_vec();
        let rows = [row([Some("1.50"), Some("a \"b\"\nc,d"), None]), row([Some("NaN"), Some(""), Some("12345678901234567890")])];
        let path = std::env::temp_dir().join(format!("ferrit-export-{}-{name}", std::process::id()));
        let done = write(&path, format, &columns, |writer| writer.rows(&rows)).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        (done, bytes)
    }

    #[test]
    fn csv() {
        let text = String::from_utf8(export("a.csv", Format::Csv).1).unwrap();
        assert_eq!(text, "\u{feff}id,te;xt,id\r\n1.50,\"a \"\"b\"\"\nc,d\",\r\nNaN,\"\",12345678901234567890\r\n");
        let text = String::from_utf8(export("b.csv", Format::CsvSemicolon).1).unwrap();
        assert!(text.starts_with("\u{feff}id;\"te;xt\";id\r\n"));
    }

    #[test]
    fn json() {
        let (_, bytes) = export("a.json", Format::Json);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"id\": 1.50") && text.contains("\"id_2\": 12345678901234567890"), "{text}");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value[0]["te;xt"], "a \"b\"\nc,d");
        assert!(value[0]["id_2"].is_null() && value[1]["id"] == "NaN");
    }

    #[test]
    fn excel() {
        let (done, bytes) = export("a.xlsx", Format::Excel);
        assert_eq!(done, Exported { rows: 2, shortened: 0 });
        assert!(bytes.starts_with(b"PK"));
        assert_eq!((excel_number("123456789012345"), excel_number("1234567890123456")), (Some(123456789012345.0), None));
        assert_eq!((excel_number("inf"), excel_number("-0.25")), (None, Some(-0.25)));
        assert_eq!(cut("ab😀c", 3), "ab");
    }

    #[test]
    fn a_failure_keeps_the_old_file() {
        let path = std::env::temp_dir().join(format!("ferrit-export-{}-old.csv", std::process::id()));
        std::fs::write(&path, "old").unwrap();
        let columns = [Column { name: "a".into(), type_name: String::new(), numeric: false }];
        assert!(write(&path, Format::Csv, &columns, |_| anyhow::bail!("no")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        std::fs::remove_file(&path).unwrap();
    }
}
