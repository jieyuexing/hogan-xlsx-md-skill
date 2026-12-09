use hogan_xlsx::{Format, Options, read_bytes};
use std::io::{Cursor, Write};
use std::time::Instant;
use zip::{ZipWriter, write::SimpleFileOptions};

fn col_name(mut n: usize) -> String {
    let mut chars = Vec::new();
    while n > 0 {
        n -= 1;
        chars.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    chars.into_iter().rev().collect()
}

fn synthetic_grid_paper_xlsx(rows: usize) -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let spans = [
        (1, 3, "No"),
        (4, 13, "Item"),
        (14, 21, "Type"),
        (22, 30, "Description"),
    ];
    let mut sheet_rows = String::new();
    let mut merges = String::new();
    for r in 1..=rows {
        sheet_rows.push_str(&format!(r#"<row r="{r}">"#));
        for &(from, to, label) in &spans {
            let cell_ref = format!("{}{r}", col_name(from));
            let style = if r == 1 { 1 } else { 2 };
            let value = if r == 1 {
                label.to_owned()
            } else {
                format!("{label}-{}", r - 1)
            };
            sheet_rows.push_str(&format!(
                r#"<c r="{cell_ref}" s="{style}" t="inlineStr"><is><t>{value}</t></is></c>"#
            ));
            merges.push_str(&format!(
                r#"<mergeCell ref="{}{r}:{}{r}"/>"#,
                col_name(from),
                col_name(to)
            ));
        }
        sheet_rows.push_str("</row>");
    }
    let worksheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData>{sheet_rows}</sheetData><mergeCells>{merges}</mergeCells></worksheet>"#
    );
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}"><fonts count="2"><font/><font><b/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFD9E1F2"/></patternFill></fill></fills><borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs count="3"><xf/><xf fontId="1" fillId="2" borderId="1"/><xf borderId="1"/></cellXfs></styleSheet>"#
    );
    let parts = [
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Spec" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rIdS" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", worksheet),
    ];
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buf);
        for (name, data) in parts {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

fn main() {
    let bytes = synthetic_grid_paper_xlsx(80);
    let opts = Options {
        format: Format::Json,
        ..Options::default()
    };
    let _ = read_bytes(&bytes, "synthetic-spec.xlsx", &opts).unwrap();
    let iterations = 20;
    let start = Instant::now();
    let mut last = serde_json::Value::Null;
    for _ in 0..iterations {
        last = read_bytes(&bytes, "synthetic-spec.xlsx", &opts).unwrap();
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0 / iterations as f64;
    let md = read_bytes(&bytes, "synthetic-spec.xlsx", &Options::default()).unwrap();
    let md_len = md["markdown"].as_str().unwrap().len();
    println!(
        "synthetic_80x30: zip_bytes={} rawCols={} compressedColsMax={} md_bytes={} avg_ms={elapsed_ms:.2}",
        bytes.len(),
        last["sheets"][0]["rawCols"],
        last["sheets"][0]["compressedColsMax"],
        md_len
    );
}
