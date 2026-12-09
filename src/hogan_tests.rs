//! Layout regressions on synthetic workbooks built in code (no binary fixtures).
use super::*;
use serde::Deserialize;
use std::{collections::BTreeSet, fs, io::Write, path::PathBuf};
use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const DRAWING_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

// cellXfs: 0 plain, 1 header (bold + fill + border), 2 bordered, 3 struck,
// 4..=8 weekday formats aaa/aaaa/ddd/dddd/yyyy/mm/dd(aaa), 9 built-in date,
// 10 bordered + struck, 11 white fill only, 12 bordered + yellow highlight fill.
const STYLES: &str = r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="5"><numFmt numFmtId="170" formatCode="aaa"/><numFmt numFmtId="171" formatCode="aaaa"/><numFmt numFmtId="172" formatCode="ddd"/><numFmt numFmtId="173" formatCode="dddd"/><numFmt numFmtId="174" formatCode="yyyy/mm/dd(aaa)"/></numFmts><fonts count="3"><font><sz val="11"/></font><font><b/><sz val="11"/></font><font><strike/><sz val="11"/></font></fonts><fills count="5"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFD9E1F2"/><bgColor indexed="64"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor theme="0"/><bgColor indexed="64"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor rgb="00FFF2CC"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs count="13"><xf/><xf fontId="1" fillId="2" borderId="1"/><xf borderId="1"/><xf fontId="2"/><xf numFmtId="170"/><xf numFmtId="171"/><xf numFmtId="172"/><xf numFmtId="173"/><xf numFmtId="174"/><xf numFmtId="14"/><xf fontId="2" borderId="1"/><xf fillId="3"/><xf fillId="4" borderId="1"/></cellXfs></styleSheet>"#;

#[derive(Default)]
struct Sheet {
    name: &'static str,
    state: Option<&'static str>,
    xml: String,
    /// (Id, relationship type suffix, Target, external)
    rels: Vec<(&'static str, &'static str, String, bool)>,
    parts: Vec<(String, String)>,
}

fn s(reference: &str, style: u32, text: &str) -> String {
    format!(r#"<c r="{reference}" s="{style}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}
fn n(reference: &str, style: u32, value: &str) -> String {
    format!(r#"<c r="{reference}" s="{style}"><v>{value}</v></c>"#)
}
fn row(r: u32, attrs: &str, cells: &[String]) -> String {
    format!(r#"<row r="{r}"{attrs}>{}</row>"#, cells.concat())
}
fn sheet_xml(rows: &[String], tail: &str) -> String {
    format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData>{}</sheetData>{tail}</worksheet>"#,
        rows.concat()
    )
}
fn merges(refs: &[&str]) -> String {
    format!(
        "<mergeCells>{}</mergeCells>",
        refs.iter()
            .map(|r| format!(r#"<mergeCell ref="{r}"/>"#))
            .collect::<String>()
    )
}
fn col(c: u32) -> String {
    book::column_name(c)
}

fn workbook_file(sheets: &[Sheet], shared: &[&str]) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("synthetic.xlsx");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let mut parts = vec![
        (
            "xl/workbook.xml".to_owned(),
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets>{}</sheets></workbook>"#,
                sheets
                    .iter()
                    .enumerate()
                    .map(|(i, sh)| format!(
                        r#"<sheet name="{}" sheetId="{}"{} r:id="rId{}"/>"#,
                        sh.name,
                        i + 1,
                        sh.state
                            .map_or_else(String::new, |s| format!(r#" state="{s}""#)),
                        i + 1
                    ))
                    .collect::<String>()
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PKG}">{}<Relationship Id="rIdS" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rIdT" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#,
                (1..=sheets.len())
                    .map(|i| format!(
                        r#"<Relationship Id="rId{i}" Type="{REL}/worksheet" Target="worksheets/sheet{i}.xml"/>"#
                    ))
                    .collect::<String>()
            ),
        ),
        ("xl/styles.xml".to_owned(), STYLES.to_owned()),
        (
            "xl/sharedStrings.xml".to_owned(),
            format!(r#"<sst xmlns="{MAIN}">{}</sst>"#, shared.concat()),
        ),
    ];
    for (i, sheet) in sheets.iter().enumerate() {
        parts.push((
            format!("xl/worksheets/sheet{}.xml", i + 1),
            sheet.xml.clone(),
        ));
        if !sheet.rels.is_empty() {
            let rels: String = sheet
                .rels
                .iter()
                .map(|(id, kind, target, external)| {
                    format!(
                        r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"{}/>"#,
                        if *external {
                            r#" TargetMode="External""#
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            parts.push((
                format!("xl/worksheets/_rels/sheet{}.xml.rels", i + 1),
                format!(r#"<Relationships xmlns="{PKG}">{rels}</Relationships>"#),
            ));
        }
        parts.retain(|(name, _)| sheet.parts.iter().all(|(own, _)| own != name));
        parts.extend(sheet.parts.iter().cloned());
    }
    for (name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    (dir, path)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct TestOptions {
    #[serde(default)]
    sheets: Vec<String>,
    #[serde(default)]
    format: Format,
    #[serde(default)]
    strike_mode: StrikeMode,
    #[serde(default)]
    include_hidden: bool,
    include_callouts: Option<bool>,
    #[serde(default)]
    include_formulas: bool,
}

fn hogan(path: &Path, extra: Value) -> Value {
    let parsed: TestOptions = serde_json::from_value(extra).unwrap();
    read_path(
        path,
        &Options {
            sheets: parsed.sheets,
            format: parsed.format,
            strike: parsed.strike_mode,
            include_hidden: parsed.include_hidden,
            include_callouts: parsed.include_callouts.unwrap_or(true),
            include_formulas: parsed.include_formulas,
            ..Options::default()
        },
    )
    .unwrap()
}
fn regions<'a>(report: &'a Value, sheet: &str) -> &'a Vec<Value> {
    report["sheets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == sheet)
        .unwrap()["regions"]
        .as_array()
        .unwrap()
}
fn of_kind<'a>(report: &'a Value, sheet: &str, kind: &str) -> Vec<&'a Value> {
    regions(report, sheet)
        .iter()
        .filter(|r| r["kind"] == kind)
        .collect()
}
fn cells(region: &Value) -> Vec<Vec<String>> {
    region["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| serde_json::from_value(r["cells"].clone()).unwrap())
        .collect()
}

const DB_HEADERS: [&str; 9] = [
    "番号",
    "物理名",
    "論理名",
    "型",
    "サイズ",
    "PK",
    "UK",
    "NL",
    "備考",
];

/// Four-cell key/value metadata directly above a nine-column table.
fn kv_over_table() -> Sheet {
    let header: Vec<String> = DB_HEADERS
        .iter()
        .enumerate()
        .map(|(c, h)| s(&format!("{}2", col(c as u32 + 1)), 1, h))
        .collect();
    let data = |r: u32, values: [&str; 9]| {
        let cells: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(c, v)| s(&format!("{}{r}", col(c as u32 + 1)), 2, v))
            .collect();
        row(r, "", &cells)
    };
    Sheet {
        name: "products",
        xml: sheet_xml(
            &[
                row(
                    1,
                    "",
                    &[
                        s("A1", 1, "テーブル名"),
                        s("B1", 2, "products"),
                        s("C1", 1, "論理名"),
                        s("D1", 2, "商品"),
                    ],
                ),
                row(2, "", &header),
                data(3, ["1", "id", "商品id", "int", "", "○", "", "", ""]),
                data(4, ["2", "name", "商品名", "varchar", "256", "", "", "", ""]),
            ],
            "",
        ),
        ..Sheet::default()
    }
}

#[test]
fn key_value_metadata_does_not_collapse_into_the_nine_column_table() {
    let (_dir, path) = workbook_file(&[kv_over_table()], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let kv = of_kind(&report, "products", "kv-table");
    assert_eq!(kv.len(), 1);
    assert_eq!(
        kv[0]["fields"],
        json!([{"row":1,"key":"テーブル名","value":"products"},{"row":1,"key":"論理名","value":"商品"}])
    );
    let tables = of_kind(&report, "products", "table");
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0]["columns"], json!(DB_HEADERS));
    assert_eq!(
        cells(tables[0])[1][..5],
        ["2", "name", "商品名", "varchar", "256"]
    );
    assert_eq!(report["sheets"][0]["compressedColsMax"], 9);
    let markdown = hogan(&path, json!({}))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        markdown
            .matches("| 番号 | 物理名 | 論理名 | 型 | サイズ | PK | UK | NL | 備考 |")
            .count(),
        1
    );
}

#[test]
fn two_level_header_spans_twenty_six_columns_and_narrow_headers_keep_data_columns() {
    let mut header1 = vec![s("A1", 1, "No"), s("B1", 1, "Name"), s("C1", 1, "Env")];
    header1.extend((4..=26).map(|c| s(&format!("{}1", col(c)), 1, "")));
    let header2: Vec<String> = (3..=26)
        .map(|c| s(&format!("{}2", col(c)), 1, &format!("e{}", c - 2)))
        .collect();
    let mut rows = vec![row(1, "", &header1), row(2, "", &header2)];
    for r in 3..=5 {
        let cells: Vec<String> = (1..=26)
            .map(|c| s(&format!("{}{r}", col(c)), 2, &format!("v{c}-{r}")))
            .collect();
        rows.push(row(r, "", &cells));
    }
    let nested = Sheet {
        name: "config",
        xml: sheet_xml(&rows, &merges(&["A1:A2", "B1:B2", "C1:Z1"])),
        ..Sheet::default()
    };
    let mut wide_rows = vec![row(1, "", &[s("A1", 1, "区分"), s("B1", 1, "内容")])];
    for r in 2..=5 {
        let cells: Vec<String> = ["A", "B", "C", "D"]
            .iter()
            .map(|c| s(&format!("{c}{r}"), 2, &format!("{c}{r}")))
            .collect();
        wide_rows.push(row(r, "", &cells));
    }
    let wide = Sheet {
        name: "wide",
        xml: sheet_xml(&wide_rows, ""),
        ..Sheet::default()
    };
    let (_dir, path) = workbook_file(&[nested, wide], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let tables = of_kind(&report, "config", "table");
    assert_eq!(tables.len(), 1);
    let columns: Vec<String> = serde_json::from_value(tables[0]["columns"].clone()).unwrap();
    assert_eq!(columns.len(), 26);
    assert_eq!(columns[..3], ["No", "Name", "Env / e1"]);
    assert_eq!(columns[25], "Env / e24");
    assert_eq!(tables[0]["headerRowCount"], 2);
    let rows = cells(tables[0]);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.len() == 26));
    assert_eq!(rows[0][25], "v26-3");
    let wide = of_kind(&report, "wide", "table");
    assert_eq!(wide.len(), 1);
    assert_eq!(wide[0]["columns"], json!(["区分", "内容", "", ""]));
    assert_eq!(cells(wide[0])[0], ["A2", "B2", "C2", "D2"]);
}

#[test]
fn borderless_grid_fills_vertical_merges_and_bullet_prose_stays_notes() {
    let merged = Sheet {
        name: "merged",
        xml: sheet_xml(
            &[
                row(
                    1,
                    "",
                    &[
                        s("A1", 0, "カテゴリ"),
                        s("B1", 0, "商品"),
                        s("C1", 0, "価格"),
                    ],
                ),
                row(
                    2,
                    "",
                    &[s("A2", 0, "果物"), s("B2", 0, "りんご"), n("C2", 0, "150")],
                ),
                row(3, "", &[s("B3", 0, "みかん"), n("C3", 0, "80")]),
                row(4, "", &[s("B4", 0, "バナナ"), n("C4", 0, "120")]),
            ],
            &merges(&["A2:A4"]),
        ),
        ..Sheet::default()
    };
    let prose = Sheet {
        name: "prose",
        xml: sheet_xml(
            &[
                row(
                    1,
                    "",
                    &[s("A1", 0, "・"), s("B1", 0, "本書は設定一覧である。")],
                ),
                row(2, "", &[s("A2", 0, "・"), s("B2", 0, "各列の意味を示す。")]),
                row(
                    3,
                    "",
                    &[s("A3", 0, "・"), s("B3", 0, "変更時は申請が必要。")],
                ),
                row(5, "", &[s("A5", 0, "単独の説明文")]),
                row(6, "", &[s("A6", 0, "続きの説明文")]),
            ],
            "",
        ),
        ..Sheet::default()
    };
    let (_dir, path) = workbook_file(&[merged, prose], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let tables = of_kind(&report, "merged", "table");
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0]["columns"], json!(["カテゴリ", "商品", "価格"]));
    assert_eq!(
        cells(tables[0]),
        [
            ["果物", "りんご", "150"],
            ["果物", "みかん", "80"],
            ["果物", "バナナ", "120"]
        ]
    );
    assert!(of_kind(&report, "prose", "table").is_empty());
    assert_eq!(of_kind(&report, "prose", "notes").len(), 2);
}

/// 28 grid columns merged into three logical columns; I2 carries a
/// partially struck rich run, row 3 is struck as a whole.
fn grid_paper() -> (Sheet, [&'static str; 1]) {
    let spans = [("A", "H", "項目"), ("I", "T", "内容"), ("U", "AB", "備考")];
    let mut rows = Vec::new();
    let mut refs = Vec::new();
    for r in 1..=4u32 {
        let cells: Vec<String> = spans
            .iter()
            .enumerate()
            .map(|(k, (from, _, label))| {
                let at = format!("{from}{r}");
                match (r, k) {
                    (1, _) => s(&at, 1, label),
                    (2, 1) => format!(r#"<c r="{at}" s="2" t="s"><v>0</v></c>"#),
                    (3, _) => s(&at, 10, &format!("削除{k}")),
                    _ => s(&at, 2, &format!("値{r}-{k}")),
                }
            })
            .collect();
        rows.push(row(r, "", &cells));
        refs.extend(spans.iter().map(|(a, b, _)| format!("{a}{r}:{b}{r}")));
    }
    let refs: Vec<&str> = refs.iter().map(String::as_str).collect();
    (
        Sheet {
            name: "grid",
            xml: sheet_xml(&rows, &merges(&refs)),
            ..Sheet::default()
        },
        [
            r#"<si><r><rPr><strike/></rPr><t>旧仕様</t></r><r><t xml:space="preserve"> 新仕様</t></r><rPh sb="0" eb="1"><t>キュウ</t></rPh></si>"#,
        ],
    )
}

#[test]
fn grid_paper_compresses_and_strike_modes_strip_mark_keep() {
    let (sheet, shared) = grid_paper();
    let (_dir, path) = workbook_file(&[sheet], &shared);
    let run = |mode: &str| hogan(&path, json!({"format":"json","strikeMode":mode}));
    let strip = run("strip");
    assert_eq!(strip["sheets"][0]["rawCols"], 28);
    assert_eq!(strip["sheets"][0]["compressedColsMax"], 3);
    let table = of_kind(&strip, "grid", "table")[0];
    assert_eq!(table["columns"], json!(["項目", "内容", "備考"]));
    assert_eq!(
        cells(table),
        [["値2-0", "新仕様", "値2-2"], ["値4-0", "値4-1", "値4-2"]]
    );
    assert_eq!(strip["stats"]["strikethroughsFound"], 2);
    assert_eq!(strip["stats"]["strikethroughsStripped"], 2);
    let mark = run("mark");
    let rows = cells(of_kind(&mark, "grid", "table")[0]);
    assert_eq!(rows[0][1], "~~旧仕様~~ 新仕様");
    assert_eq!(rows[1], ["~~削除0~~", "~~削除1~~", "~~削除2~~"]);
    assert_eq!(mark["stats"]["strikethroughsStripped"], 0);
    let keep = run("keep");
    let rows = cells(of_kind(&keep, "grid", "table")[0]);
    assert_eq!(rows[0][1], "旧仕様 新仕様");
    assert_eq!(rows.len(), 3);
    assert!(
        !keep.to_string().contains("キュウ"),
        "phonetic runs are skipped"
    );
}

fn hidden_book() -> (TempDir, PathBuf) {
    let main = Sheet {
        name: "本体",
        xml: sheet_xml(
            &[
                row(1, "", &[s("A1", 0, "項目"), s("B1", 0, "値")]),
                row(
                    2,
                    r#" hidden="1""#,
                    &[s("A2", 0, "下書き"), s("B2", 0, "secret-draft")],
                ),
                row(3, "", &[s("A3", 0, "名前"), s("B3", 0, "田中")]),
                row(
                    4,
                    r#" hidden="true""#,
                    &[s("A4", 0, "補助"), s("B4", 0, "helper-row")],
                ),
                row(5, "", &[s("A5", 0, "部署"), s("B5", 0, "開発")]),
            ],
            r#"<autoFilter ref="A1:B5"/><drawing r:id="rIdD"/>"#,
        ),
        rels: vec![
            ("rIdD", "drawing", "../drawings/drawing1.xml".into(), false),
            ("rIdC", "comments", "../comments1.xml".into(), false),
        ],
        parts: vec![
            (
                "xl/drawings/drawing1.xml".into(),
                drawing(
                    &(anchor(3, &shape("hidden-shape", "rect"))
                        + &anchor(2, &shape("visible-shape", "rect"))),
                ),
            ),
            (
                "xl/comments1.xml".into(),
                format!(
                    r#"<comments xmlns="{MAIN}"><authors><author>a</author></authors><commentList><comment ref="B2" authorId="0"><text><r><t>hidden-note</t></r></text></comment><comment ref="B3" authorId="0"><text><t>visible-note</t></text></comment></commentList></comments>"#
                ),
            ),
        ],
        ..Sheet::default()
    };
    let hidden = |name, state, text: &str| Sheet {
        name,
        state: Some(state),
        xml: sheet_xml(&[row(1, "", &[s("A1", 0, text)])], ""),
        ..Sheet::default()
    };
    workbook_file(
        &[
            main,
            hidden("作業用", "hidden", "hidden-sheet-text"),
            hidden("内部", "veryHidden", "very-hidden-text"),
        ],
        &[],
    )
}

#[test]
fn hidden_sheets_rows_and_their_callouts_are_skipped_counted_and_restorable() {
    let (_dir, path) = hidden_book();
    let secrets = [
        "secret-draft",
        "helper-row",
        "hidden-sheet-text",
        "very-hidden-text",
        "hidden-note",
        "hidden-shape",
    ];
    let default = hogan(&path, json!({}));
    let markdown = default["markdown"].as_str().unwrap();
    for secret in secrets {
        assert!(!markdown.contains(secret), "{secret}");
    }
    for visible in ["田中", "開発", "visible-note", "visible-shape"] {
        assert!(markdown.contains(visible), "{visible}");
    }
    assert!(markdown.contains(
        "> Note: skipped 2 hidden sheet(s), 2 hidden row(s), 2 callout(s) on hidden rows; pass --include-hidden to include.\n"
    ));
    assert_eq!(
        default["omitted"],
        json!({"hiddenSheets":2,"hiddenRows":2,"hiddenCallouts":2})
    );
    assert_eq!(default["sheetSummaries"].as_array().unwrap().len(), 1);
    assert_eq!(default["sheetSummaries"][0]["omittedRows"], 2);
    assert_eq!(default["sheetSummaries"][0]["omittedCallouts"], 2);
    assert_eq!(default["sheetSummaries"][0]["calloutCount"], 2);

    let all = hogan(&path, json!({"includeHidden":true}));
    let markdown = all["markdown"].as_str().unwrap();
    for secret in secrets {
        assert!(markdown.contains(secret), "{secret}");
    }
    assert!(!markdown.contains("> Note:"));
    assert_eq!(
        all["omitted"],
        json!({"hiddenSheets":0,"hiddenRows":0,"hiddenCallouts":0})
    );
    assert_eq!(all["sheetSummaries"].as_array().unwrap().len(), 3);
    assert_eq!(all["sheetSummaries"][0]["calloutCount"], 4);

    let quiet = hogan(&path, json!({"includeCallouts":false,"format":"json"}));
    assert_eq!(quiet["sheets"][0]["callouts"], json!([]));
    assert_eq!(quiet["omitted"]["hiddenCallouts"], 0);
}

fn shape(text: &str, preset: &str) -> String {
    format!(
        r#"<xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="s"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="{preset}"/></xdr:spPr><xdr:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#
    )
}
fn anchor(row: u32, inner: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{row}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>{inner}<xdr:clientData/></xdr:twoCellAnchor>"#,
        row + 2
    )
}
fn alternate(choice: &str, fallback: &str) -> String {
    format!(
        r#"<mc:AlternateContent><mc:Choice Requires="a14">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#
    )
}
fn drawing(body: &str) -> String {
    format!(
        r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING_A}" xmlns:mc="{MC}" xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main">{body}</xdr:wsDr>"#
    )
}

#[test]
fn alternate_content_groups_comments_and_external_links() {
    let group = format!(
        r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="9" name="g"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{}{}</xdr:grpSp>"#,
        shape("グループ1", "rect"),
        shape("グループ2", "ellipse")
    );
    let body = [
        anchor(1, &alternate(&shape("注記", "wedgeRectCallout"), &shape("注記", "wedgeRectCallout"))),
        alternate(&anchor(5, &shape("外側", "rect")), &anchor(5, &shape("外側", "rect"))),
        anchor(9, &alternate("<xdr:pic/>", &shape("フォールバック", "rect"))),
        anchor(12, &group),
        format!(
            r#"<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="1" cy="1"/>{}<xdr:clientData/></xdr:absoluteAnchor>"#,
            shape("絶対位置", "rect")
        ),
    ]
    .concat();
    let sheet = Sheet {
        name: "図",
        xml: sheet_xml(
            &[
                row(1, "", &[s("A1", 0, "種別"), s("B1", 0, "リンク")]),
                row(2, "", &[s("A2", 0, "外部"), s("B2", 0, "公式サイト")]),
                row(3, "", &[s("A3", 0, "内部"), s("B3", 0, "シートへ")]),
                row(4, "", &[s("A4", 0, "メール"), s("B4", 0, "問い合わせ")]),
            ],
            r#"<hyperlinks><hyperlink ref="B2" r:id="rIdH1"/><hyperlink ref="B3" location="'図'!A1" display="シートへ"/><hyperlink ref="B4" r:id="rIdH2"/></hyperlinks><drawing r:id="rIdD"/>"#,
        ),
        rels: vec![
            (
                "rIdH1",
                "hyperlink",
                "https://example.org/spec (v2)".into(),
                true,
            ),
            ("rIdH2", "hyperlink", "mailto:support".into(), true),
            ("rIdD", "drawing", "/xl/drawings/drawing1.xml".into(), false),
            ("rIdC", "comments", "../comments1.xml".into(), false),
        ],
        parts: vec![
            ("xl/drawings/drawing1.xml".into(), drawing(&body)),
            (
                "xl/comments1.xml".into(),
                format!(
                    r#"<comments xmlns="{MAIN}"><commentList><comment ref="$B$2" authorId="0"><text><r><t>レビュー済み</t></r><rPh sb="0" eb="1"><t>ヨミ</t></rPh></text></comment></commentList></comments>"#
                ),
            ),
        ],
        ..Sheet::default()
    };
    let (_dir, path) = workbook_file(&[sheet], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let callouts = report["sheets"][0]["callouts"].as_array().unwrap();
    let texts: Vec<&str> = callouts
        .iter()
        .map(|c| c["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "注記",
            "外側",
            "フォールバック",
            "グループ1",
            "グループ2",
            "絶対位置",
            "レビュー済み"
        ]
    );
    let by_text = |t: &str| callouts.iter().find(|c| c["text"] == t).unwrap();
    assert_eq!(by_text("注記")["shapeType"], "callout");
    assert_eq!(by_text("注記")["anchorRef"], "B2");
    assert_eq!(by_text("外側")["anchorRow"], 6);
    assert_eq!(by_text("フォールバック")["anchorRow"], 10);
    assert_eq!(by_text("グループ2")["shapeType"], "ellipse");
    assert_eq!(by_text("絶対位置")["anchorRef"], "A1");
    assert_eq!(by_text("レビュー済み")["shapeType"], "comment");
    assert_eq!(by_text("レビュー済み")["nearText"], "外部 公式サイト");
    let table = of_kind(&report, "図", "table")[0];
    assert_eq!(
        table["rows"][0]["links"],
        json!([null, "https://example.org/spec (v2)"])
    );
    assert_eq!(table["rows"][0]["cells"], json!(["外部", "公式サイト"]));
    let markdown = hogan(&path, json!({}))["markdown"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(markdown.contains("| 外部 | [公式サイト](https://example.org/spec%20%28v2%29) |"));
    assert!(markdown.contains("| 内部 | シートへ |"));
    assert!(markdown.contains("| メール | 問い合わせ |"));
    assert!(!markdown.contains("mailto:"));
    assert!(markdown.contains("- [B2 → 外部 公式サイト] レビュー済み\n"));
}

#[test]
fn weekday_and_date_number_formats() {
    let rows: Vec<String> = (4..=9)
        .enumerate()
        .map(|(i, style)| {
            row(
                i as u32 + 1,
                "",
                &[n(&format!("A{}", i + 1), style, "41153")],
            )
        })
        .chain([row(7, "", &[n("A7", 0, "0.30000000000000004")])])
        .collect();
    let sheet = Sheet {
        name: "dates",
        xml: sheet_xml(&rows, ""),
        ..Sheet::default()
    };
    let (_dir, path) = workbook_file(&[sheet], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let lines: Vec<&str> = of_kind(&report, "dates", "notes")[0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        lines,
        [
            "土",
            "土曜日",
            "Sat",
            "Saturday",
            "2012-09-01(土)",
            "2012-09-01",
            "0.3"
        ]
    );
}

#[test]
fn markdown_and_json_formats_never_duplicate_data() {
    let (_dir, path) = workbook_file(&[kv_over_table()], &[]);
    let markdown = hogan(&path, json!({"format":"markdown"}));
    assert!(
        markdown["markdown"]
            .as_str()
            .unwrap()
            .starts_with("# synthetic.xlsx\n")
    );
    assert!(markdown.get("sheets").is_none());
    let summary = markdown["sheetSummaries"][0].as_object().unwrap();
    assert_eq!(
        summary.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "name",
            "index",
            "rawRows",
            "rawCols",
            "compressedColsMax",
            "regionCount",
            "calloutCount",
            "omittedRows",
            "omittedCallouts"
        ])
    );
    let json = hogan(&path, json!({"format":"json"}));
    assert!(json.get("markdown").is_none());
    assert!(json.get("sheetSummaries").is_none());
    assert!(json["sheets"][0]["regions"].is_array());
    assert!(json["sheets"][0]["callouts"].is_array());
    for report in [&markdown, &json] {
        assert!(report["omitted"].is_object() && report["stats"].is_object());
        assert_eq!(report["sourceSha256"].as_str().unwrap().len(), 64);
    }
    assert_eq!(markdown["stats"], json["stats"]);
}

#[test]
fn sheet_selection_keeps_workbook_order_and_index() {
    let (sheet, shared) = grid_paper();
    let (_dir, path) = workbook_file(&[kv_over_table(), sheet], &shared);
    let report = hogan(&path, json!({"sheets":["grid"],"format":"json"}));
    assert_eq!(report["sheets"].as_array().unwrap().len(), 1);
    assert_eq!(report["sheets"][0]["index"], 1);
    assert_eq!(report["sheets"][0]["regions"][0]["id"], "1:r0");
}

#[test]
fn read_bytes_matches_read_path_and_rejects_invalid_inputs() {
    let (_dir, path) = workbook_file(&[kv_over_table()], &[]);
    let bytes = fs::read(&path).unwrap();
    let from_path = read_path(&path, &Options::default()).unwrap();
    let from_bytes = read_bytes(&bytes, "synthetic.xlsx", &Options::default()).unwrap();
    assert_eq!(from_path, from_bytes);

    let err = read_path(
        &path,
        &Options {
            sheets: vec!["products".into(); 65],
            ..Options::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("at most 64"), "{err}");

    let err = read_path(
        &path,
        &Options {
            sheets: vec!["missing".into()],
            ..Options::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("sheet not found: missing"), "{err}");
}

#[test]
fn non_zip_and_legacy_xls_report_clear_conversion_guidance() {
    let dir = TempDir::new().unwrap();
    let xls = dir.path().join("legacy.xls");
    fs::write(&xls, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1dummy-ole2").unwrap();
    let err = read_path(&xls, &Options::default())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(
            "not an .xlsx (OOXML) file; legacy .xls is not supported, save it as .xlsx in Excel"
        ),
        "{err}"
    );
    assert!(!err.contains("Could not find EOCD"), "{err}");
}

#[test]
fn decompression_limits_and_unsafe_zip_entries_are_enforced() {
    let (_dir, path) = workbook_file(&[kv_over_table()], &[]);
    let bytes = fs::read(&path).unwrap();
    let err = read_bytes(
        &bytes,
        "synthetic.xlsx",
        &Options {
            max_bytes: Some(128),
            ..Options::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("compressed size limit exceeded"), "{err}");

    let err = read_bytes(
        &bytes,
        "synthetic.xlsx",
        &Options {
            max_expanded_bytes: Some(256),
            ..Options::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("cumulative expanded size limit exceeded"),
        "{err}"
    );

    let dir = TempDir::new().unwrap();
    let traversal = dir.path().join("traversal.xlsx");
    let mut zip = ZipWriter::new(fs::File::create(&traversal).unwrap());
    zip.start_file("../evil.xml", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"<a/>").unwrap();
    zip.finish().unwrap();
    let err = read_path(&traversal, &Options::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("unsafe or duplicate ZIP part"), "{err}");

    let symlink = dir.path().join("symlink.xlsx");
    let mut zip = ZipWriter::new(fs::File::create(&symlink).unwrap());
    zip.add_symlink(
        "xl/workbook.xml",
        "/etc/passwd",
        SimpleFileOptions::default(),
    )
    .unwrap();
    zip.finish().unwrap();
    let err = read_path(&symlink, &Options::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("symlink ZIP parts are not supported"), "{err}");
}

#[test]
fn multiple_external_hyperlinks_keep_last_in_reverse_order() {
    let sheet = Sheet {
        name: "links",
        xml: sheet_xml(
            &[
                row(1, "", &[s("A1", 0, "項目"), s("B1", 0, "URL")]),
                row(2, "", &[s("A2", 0, "公式"), s("B2", 0, "サイト")]),
            ],
            r#"<hyperlinks><hyperlink ref="B2" r:id="rId1"/><hyperlink ref="B2" r:id="rId2"/></hyperlinks>"#,
        ),
        rels: vec![
            (
                "rId1",
                "hyperlink",
                "https://example.org/first".into(),
                true,
            ),
            ("rId2", "hyperlink", "https://example.org/last".into(), true),
        ],
        ..Sheet::default()
    };
    let (_dir, path) = workbook_file(&[sheet], &[]);
    let report = hogan(&path, json!({"format":"json"}));
    let table = of_kind(&report, "links", "table")[0];
    assert_eq!(
        table["rows"][0]["links"],
        json!([null, "https://example.org/last"])
    );
}

#[test]
fn output_budget_truncates_markdown_lines_and_json_regions() {
    let mut markdown =
        json!({"markdown":"# a\n| 中文 | \"x\" |\n".repeat(40),"stats":{"regionsDetected":3}});
    limit_hogan(&mut markdown, 400).unwrap();
    assert!(encoded_len(&markdown).unwrap() <= 400);
    assert_eq!(markdown["truncated"], true);
    assert_eq!(markdown["outputTruncated"], true);
    let kept = markdown["markdown"].as_str().unwrap();
    assert!(!kept.is_empty() && kept.ends_with('\n'));
    assert_eq!(markdown["stats"]["regionsDetected"], 3);

    let region = json!({"id":"0:r0","rows":[["中文".repeat(30)]]});
    let mut sheets = json!({"sheets":[
        {"name":"a","regions":[region.clone(), region.clone()],"callouts":[]},
        {"name":"b","regions":[region],"callouts":[]}
    ]});
    let full = encoded_len(&sheets).unwrap();
    limit_hogan(&mut sheets, full - 10).unwrap();
    assert!(encoded_len(&sheets).unwrap() <= full - 10);
    assert_eq!(sheets["truncated"], true);
    assert_eq!(sheets["outputTruncated"], true);
    assert_eq!(sheets["sheets"][0]["regions"].as_array().unwrap().len(), 2);
    assert!(
        sheets["sheets"]
            .get(1)
            .is_none_or(|s| s["regions"].as_array().unwrap().is_empty())
    );
}

#[test]
fn max_output_bytes_and_summarize_bytes_work_end_to_end() {
    let (sheet, shared) = grid_paper();
    let (_dir, path) = workbook_file(&[kv_over_table(), sheet], &shared);
    let bytes = fs::read(&path).unwrap();

    let summary_md = summarize_bytes(&bytes, "spec.xlsx", &Options::default()).unwrap();
    let summary_text = summary_md.as_str().unwrap();
    assert!(summary_text.contains("| products | 4 | 9 | 9 |"));
    assert!(summary_text.contains("| grid | 4 | 28 | 3 |"));
    assert!(!summary_text.contains("商品id"));

    let summary_json = summarize_bytes(
        &bytes,
        "spec.xlsx",
        &Options {
            format: Format::Json,
            ..Options::default()
        },
    )
    .unwrap();
    let arr = summary_json.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[1]["rawCols"], 28);
    assert_eq!(arr[1]["compressedColsMax"], 3);
    assert!(arr[1]["estimatedBytes"].as_u64().unwrap() > 0);

    let full_json = read_bytes(
        &bytes,
        "spec.xlsx",
        &Options {
            format: Format::Json,
            ..Options::default()
        },
    )
    .unwrap();
    let full_len = encoded_len(&full_json).unwrap();
    let limited_json = read_bytes(
        &bytes,
        "spec.xlsx",
        &Options {
            format: Format::Json,
            max_output_bytes: Some(full_len - 50),
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(limited_json["truncated"], true);
    assert_eq!(limited_json["outputTruncated"], true);
    assert_eq!(limited_json["stats"], full_json["stats"]);
}

#[test]
fn yellow_revision_row_does_not_split_table_or_break_kv() {
    let sheet = Sheet {
        name: "spec",
        xml: sheet_xml(
            &[
                row(1, "", &[s("A1", 1, "版数"), s("B1", 12, "v2.5 (差分あり)")]),
                row(
                    3,
                    "",
                    &[s("A3", 1, "No"), s("B3", 1, "項目"), s("C3", 1, "型")],
                ),
                row(
                    4,
                    "",
                    &[s("A4", 2, "1"), s("B4", 2, "取引ID"), s("C4", 2, "VARCHAR")],
                ),
                row(
                    5,
                    "",
                    &[
                        s("A5", 12, "2"),
                        s("B5", 12, "決済トークン"),
                        s("C5", 12, "VARCHAR"),
                    ],
                ),
                row(
                    6,
                    "",
                    &[
                        s("A6", 2, "3"),
                        s("B6", 2, "冪等キー"),
                        s("C6", 2, "VARCHAR"),
                    ],
                ),
            ],
            "",
        ),
        ..Default::default()
    };
    let (_dir, path) = workbook_file(&[sheet], &[]);
    let out = read_path(
        &path,
        &Options {
            format: Format::Json,
            ..Options::default()
        },
    )
    .unwrap();
    let regions = out["sheets"][0]["regions"].as_array().unwrap();
    let kv = regions.iter().find(|r| r["kind"] == "kv-table").unwrap();
    assert_eq!(kv["fields"][0]["key"], "版数");
    assert_eq!(kv["fields"][0]["value"], "v2.5 (差分あり)");
    let tables: Vec<_> = regions.iter().filter(|r| r["kind"] == "table").collect();
    assert_eq!(
        tables.len(),
        1,
        "yellow highlight row must not split table: {regions:?}"
    );
    assert_eq!(tables[0]["rows"].as_array().unwrap().len(), 3);
}

#[test]
fn theme_highlight_row_does_not_split_table_or_break_kv() {
    // accent2 is redefined as blue so the header fill only stays visible when
    // the workbook theme (not the Office default orange) is read.
    let theme = format!(
        r#"<a:theme xmlns:a="{DRAWING_A}" name="t"><a:themeElements><a:clrScheme name="t"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="5B9BD5"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme></a:themeElements></a:theme>"#
    );
    // cellXfs: 0 plain, 1 header (accent2 fill only, no bold), 2 bordered,
    // 3 bordered + accent4 tint 0.8, 4 bordered + accent4.
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}"><fonts count="1"><font/></fonts><fills count="5"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor theme="5"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor theme="7" tint="0.79998168889431442"/></patternFill></fill><fill><patternFill patternType="solid"><fgColor theme="7"/></patternFill></fill></fills><borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs count="5"><xf/><xf fillId="2" borderId="1"/><xf borderId="1"/><xf fillId="3" borderId="1"/><xf fillId="4" borderId="1"/></cellXfs></styleSheet>"#
    );
    let sheet = Sheet {
        name: "spec",
        xml: sheet_xml(
            &[
                row(1, "", &[s("A1", 1, "版数"), s("B1", 4, "v2.5 (差分あり)")]),
                row(
                    3,
                    "",
                    &[s("A3", 1, "No"), s("B3", 1, "項目"), s("C3", 1, "型")],
                ),
                row(
                    4,
                    "",
                    &[s("A4", 2, "1"), s("B4", 2, "取引ID"), s("C4", 2, "VARCHAR")],
                ),
                row(
                    5,
                    "",
                    &[
                        s("A5", 3, "2"),
                        s("B5", 3, "決済トークン"),
                        s("C5", 3, "VARCHAR"),
                    ],
                ),
                row(
                    6,
                    "",
                    &[
                        s("A6", 2, "3"),
                        s("B6", 2, "冪等キー"),
                        s("C6", 2, "VARCHAR"),
                    ],
                ),
            ],
            "",
        ),
        // The theme lives at a non-default path reachable only through the
        // workbook relationship, so the rels lookup (not the fallback) is tested.
        parts: vec![
            ("xl/styles.xml".to_owned(), styles),
            ("xl/theme/custom.xml".to_owned(), theme),
            (
                "xl/_rels/workbook.xml.rels".to_owned(),
                format!(
                    r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rIdS" Type="{REL}/styles" Target="styles.xml"/><Relationship Id="rIdT" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rIdH" Type="{REL}/theme" Target="theme/custom.xml"/></Relationships>"#
                ),
            ),
        ],
        ..Default::default()
    };
    let (_dir, path) = workbook_file(&[sheet], &[]);
    let out = hogan(&path, json!({"format": "json"}));
    let regions = out["sheets"][0]["regions"].as_array().unwrap();
    let kv = regions.iter().find(|r| r["kind"] == "kv-table").unwrap();
    assert_eq!(kv["fields"][0]["key"], "版数");
    assert_eq!(kv["fields"][0]["value"], "v2.5 (差分あり)");
    let tables: Vec<_> = regions.iter().filter(|r| r["kind"] == "table").collect();
    assert_eq!(
        tables.len(),
        1,
        "theme highlight row split table: {regions:?}"
    );
    assert_eq!(tables[0]["columns"], json!(["No", "項目", "型"]));
    assert_eq!(tables[0]["rows"].as_array().unwrap().len(), 3);
}
