//! Read-only grid-paper (方眼紙) XLSX layout compression into Markdown and JSON.
//! Heuristic by design: models stored OOXML text, borders, non-white fills,
//! merges, shapes and comments; does not render or evaluate formulas.

mod book;
mod drawings;
mod hogan;
#[cfg(test)]
mod hogan_tests;
mod package;
mod xml;

pub use hogan::{Format, Options, StrikeMode};
pub use package::Limits;

use serde_json::{Value, json};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid request: {0}")]
    Request(String),
    #[error("invalid or unsupported XLSX: {0}")]
    Xlsx(String),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

fn invalid(message: impl Into<String>) -> Error {
    Error::Xlsx(message.into())
}

fn validate_options(options: &Options) -> Result<Limits> {
    if options.sheets.len() > 64 || options.sheets.iter().any(|s| s.is_empty() || s.len() > 256) {
        return Err(Error::Request(
            "sheets must list at most 64 non-empty sheet names".into(),
        ));
    }
    Limits::new(options.max_bytes, options.max_expanded_bytes)
}

/// Reads and compresses a saved `.xlsx` file into Markdown or structured JSON.
pub fn read_path(path: &Path, options: &Options) -> Result<Value> {
    let limits = validate_options(options)?;
    let pkg = package::Package::read(path, limits)?;
    let file_name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    read_package(&pkg, &file_name, options)
}

/// Reads and compresses `.xlsx` archive bytes into Markdown or structured JSON.
pub fn read_bytes(bytes: &[u8], file_name: &str, options: &Options) -> Result<Value> {
    let limits = validate_options(options)?;
    let pkg = package::Package::from_bytes(bytes.to_vec(), limits)?;
    read_package(&pkg, file_name, options)
}

/// Summarizes sheet dimensions, region/callout counts, and estimated output size without emitting body content.
pub fn summarize_path(path: &Path, options: &Options) -> Result<Value> {
    let limits = validate_options(options)?;
    let pkg = package::Package::read(path, limits)?;
    let file_name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let book = book::Book::load(&pkg)?;
    hogan::summarize(&book, &file_name, options)
}

/// Summarizes archive bytes into per-sheet dimensions and estimated output size without emitting body content.
pub fn summarize_bytes(bytes: &[u8], file_name: &str, options: &Options) -> Result<Value> {
    let limits = validate_options(options)?;
    let pkg = package::Package::from_bytes(bytes.to_vec(), limits)?;
    let book = book::Book::load(&pkg)?;
    hogan::summarize(&book, file_name, options)
}

fn read_package(pkg: &package::Package, file_name: &str, options: &Options) -> Result<Value> {
    let book = book::Book::load(pkg)?;
    let mut report = hogan::read(&book, file_name, options)?;
    report["sourceSha256"] = json!(pkg.sha());
    if let Some(limit) = options.max_output_bytes
        && encoded_len(&report)? > limit
    {
        limit_hogan(&mut report, limit)?;
    }
    Ok(report)
}

/// Returns the compact JSON byte length of `value`.
pub fn encoded_len(value: &Value) -> Result<usize> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Counter(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

/// Keeps the longest whole-line Markdown prefix whose byte length is at most `max_bytes`.
pub fn truncate_markdown_lines(markdown: &str, max_bytes: usize) -> String {
    let mut kept = String::new();
    for line in markdown.split_inclusive('\n') {
        if kept.len() + line.len() > max_bytes {
            break;
        }
        kept.push_str(line);
    }
    kept
}

/// Keeps the longest whole-line Markdown prefix, or the leading regions of the
/// leading sheets in JSON mode, that fit the JSON byte budget. Stats never change.
pub fn limit_hogan(v: &mut Value, limit: usize) -> Result<()> {
    v["truncated"] = json!(true);
    v["outputTruncated"] = json!(true);
    if let Some(markdown) = v.get_mut("markdown").map(Value::take) {
        let markdown = markdown.as_str().unwrap_or_default().to_owned();
        v["markdown"] = json!("");
        let mut size = encoded_len(v)?;
        if size > limit {
            return Err(invalid(
                "response metadata exceeds output byte limit; use a smaller workbook",
            ));
        }
        let mut kept = String::new();
        for line in markdown.split_inclusive('\n') {
            let addition = encoded_len(&json!(line))? - 2;
            if size + addition > limit {
                break;
            }
            size += addition;
            kept.push_str(line);
        }
        v["markdown"] = json!(kept);
        return Ok(());
    }
    let sheets = std::mem::take(
        v.get_mut("sheets")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| invalid("response details missing"))?,
    );
    let mut size = encoded_len(v)?;
    if size > limit {
        return Err(invalid(
            "response metadata exceeds output byte limit; use a smaller workbook",
        ));
    }
    let mut kept = Vec::new();
    'sheets: for mut sheet in sheets {
        let regions = std::mem::take(sheet["regions"].as_array_mut().unwrap());
        let callouts = std::mem::take(sheet["callouts"].as_array_mut().unwrap());
        let addition = encoded_len(&sheet)? + usize::from(!kept.is_empty());
        if size + addition > limit {
            break;
        }
        size += addition;
        for (key, items) in [("regions", regions), ("callouts", callouts)] {
            for item in items {
                let list = sheet[key].as_array_mut().unwrap();
                let addition = encoded_len(&item)? + usize::from(!list.is_empty());
                if size + addition > limit {
                    kept.push(sheet);
                    break 'sheets;
                }
                size += addition;
                list.push(item);
            }
        }
        kept.push(sheet);
    }
    v["sheets"] = Value::Array(kept);
    Ok(())
}
