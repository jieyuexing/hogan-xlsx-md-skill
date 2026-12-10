use serde_json::{Value, json};
use std::{fs, io::Write, path::Path, process::Command};
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn write_sample_xlsx(path: &Path) {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let cell = |r: &str, s: u8, t: &str| {
        format!(r#"<c r="{r}" s="{s}" t="inlineStr"><is><t>{t}</t></is></c>"#)
    };
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData><row r="1">{}{}</row><row r="2">{}{}</row><row r="3" hidden="1">{}{}</row><row r="4">{}{}</row></sheetData><mergeCells><mergeCell ref="A2:A4"/></mergeCells></worksheet>"#,
        cell("A1", 1, "区分"),
        cell("B1", 1, "内容"),
        cell("A2", 2, "共通"),
        cell("B2", 3, "旧値"),
        cell("A3", 2, ""),
        cell("B3", 2, "draft-only"),
        cell("A4", 2, ""),
        cell("B4", 2, "現行値"),
    );
    let comments = format!(
        r#"<comments xmlns="{MAIN}"><commentList><comment ref="B3" authorId="0"><text><t>hidden-comment</t></text></comment><comment ref="B4" authorId="0"><text><t>確認済み</t></text></comment></commentList></comments>"#
    );
    let parts = [
        (
            "xl/workbook.xml".to_owned(),
            format!(
                r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Spec" sheetId="1" r:id="rId1"/><sheet name="Work" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/styles.xml".to_owned(),
            format!(
                r#"<styleSheet xmlns="{MAIN}"><fonts count="3"><font/><font><b/></font><font><strike/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FFDDDDDD"/></patternFill></fill></fills><borders count="2"><border/><border><left style="thin"/><right style="thin"/><top style="thin"/><bottom style="thin"/></border></borders><cellXfs count="4"><xf/><xf fontId="1" fillId="2" borderId="1"/><xf borderId="1"/><xf fontId="2" borderId="1"/></cellXfs></styleSheet>"#
            ),
        ),
        ("xl/worksheets/sheet1.xml".to_owned(), sheet),
        (
            "xl/worksheets/_rels/sheet1.xml.rels".to_owned(),
            format!(
                r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdC" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#
            ),
        ),
        ("xl/comments1.xml".to_owned(), comments),
        (
            "xl/worksheets/sheet2.xml".to_owned(),
            format!(
                r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1">{}</row></sheetData></worksheet>"#,
                cell("A1", 0, "hidden-sheet")
            ),
        ),
    ];
    let mut archive = ZipWriter::new(fs::File::create(path).unwrap());
    for (name, xml) in parts {
        archive
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(xml.as_bytes()).unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn cli_defaults_to_pure_markdown_and_supports_relative_paths_and_json() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("spec.xlsx");
    write_sample_xlsx(&path);

    let bin = env!("CARGO_BIN_EXE_hogan-xlsx");
    let md_out = Command::new(bin)
        .current_dir(dir.path())
        .arg("spec.xlsx")
        .output()
        .unwrap();
    assert!(md_out.status.success(), "{md_out:?}");
    let text = String::from_utf8(md_out.stdout).unwrap();
    assert!(text.starts_with("# spec.xlsx\n"), "{text}");
    assert!(text.contains("| 区分 | 内容 |\n|---|---|\n| 共通 | 現行値 |\n"));
    assert!(text.contains("] 確認済み"));
    for hidden in ["旧値", "draft-only", "hidden-comment", "hidden-sheet"] {
        assert!(!text.contains(hidden), "{hidden}");
    }
    assert!(md_out.stderr.is_empty());

    let json_out = Command::new(bin)
        .args([
            path.to_str().unwrap(),
            "--format",
            "json",
            "--strike",
            "mark",
            "--include-hidden",
            "--no-callouts",
            "--sheet",
            "Spec",
        ])
        .output()
        .unwrap();
    assert!(json_out.status.success(), "{json_out:?}");
    let parsed: Value = serde_json::from_slice(&json_out.stdout).unwrap();
    assert!(parsed.get("markdown").is_none());
    assert!(parsed.get("schemaVersion").is_none());
    assert!(parsed.get("operation").is_none());
    assert_eq!(parsed["sourceSha256"].as_str().unwrap().len(), 64);
    let sheets = parsed["sheets"].as_array().unwrap();
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0]["callouts"], json!([]));
    let rows: Vec<_> = sheets[0]["regions"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["cells"].clone())
        .collect();
    assert_eq!(
        rows,
        [
            json!(["共通", "~~旧値~~"]),
            json!(["共通", "draft-only"]),
            json!(["共通", "現行値"]),
        ]
    );
}

#[test]
fn cli_reports_file_errors_with_exit_1_and_arg_errors_with_exit_2() {
    let dir = tempdir().unwrap();
    let xls = dir.path().join("legacy.xls");
    fs::write(&xls, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1dummy").unwrap();

    let bin = env!("CARGO_BIN_EXE_hogan-xlsx");
    let xls_out = Command::new(bin).arg(&xls).output().unwrap();
    assert_eq!(xls_out.status.code(), Some(1));
    assert!(xls_out.stdout.is_empty());
    let err = String::from_utf8(xls_out.stderr).unwrap();
    assert!(
        err.contains(
            "not an .xlsx (OOXML) file; legacy .xls is not supported, save it as .xlsx in Excel"
        ),
        "{err}"
    );

    let arg_out = Command::new(bin)
        .args([xls.to_str().unwrap(), "--format", "html"])
        .output()
        .unwrap();
    assert_eq!(arg_out.status.code(), Some(2));
    assert!(arg_out.stdout.is_empty());
    let arg_err = String::from_utf8(arg_out.stderr).unwrap();
    assert!(arg_err.contains("invalid value 'html'"), "{arg_err}");

    let ver_out = Command::new(bin).arg("--version").output().unwrap();
    assert!(ver_out.status.success());
    let ver = String::from_utf8(ver_out.stdout).unwrap();
    let expected_ver = format!("hogan-xlsx {}", env!("CARGO_PKG_VERSION"));
    assert!(ver.contains(&expected_ver), "{ver}");
}

#[test]
fn docs_and_skill_pin_current_package_version_and_avoid_posix_only_checks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");
    let base_cmd = "cargo install --locked --git https://github.com/jieyuexing/hogan-xlsx-md-skill";
    let pinned_cmd = format!("{base_cmd} --tag v{version}");

    let skill_md = fs::read_to_string(root.join("skills/hogan-xlsx-md/SKILL.md")).unwrap();
    assert!(
        skill_md.contains(&format!("  version: {version}\n")),
        "SKILL.md metadata.version must match Cargo.toml {version}"
    );
    assert!(
        !skill_md.contains("command -v"),
        "SKILL.md must not rely on POSIX-only `command -v`"
    );

    for rel in ["skills/hogan-xlsx-md/SKILL.md", "README.md", "AGENTS.md"] {
        let content = fs::read_to_string(root.join(rel)).unwrap();
        let total = content.matches(base_cmd).count();
        let pinned = content.matches(&pinned_cmd).count();
        assert!(total > 0, "{rel} must include the cargo install command");
        assert_eq!(
            total, pinned,
            "{rel} has cargo install commands not pinned to --tag v{version}"
        );
    }
}

#[test]
fn cli_summary_and_max_bytes_truncation_behave_as_documented() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("spec.xlsx");
    write_sample_xlsx(&path);
    let bin = env!("CARGO_BIN_EXE_hogan-xlsx");

    let sum_md = Command::new(bin)
        .args([path.to_str().unwrap(), "--summary"])
        .output()
        .unwrap();
    assert!(sum_md.status.success(), "{sum_md:?}");
    let sum_text = String::from_utf8(sum_md.stdout).unwrap();
    assert!(sum_text.contains("| Sheet | Rows | Raw Cols | Compressed Cols |"));
    assert!(sum_text.contains("| Spec | 4 | 2 | 2 |"));
    assert!(!sum_text.contains("現行値"));

    let sum_json = Command::new(bin)
        .args([path.to_str().unwrap(), "--summary", "--format", "json"])
        .output()
        .unwrap();
    assert!(sum_json.status.success(), "{sum_json:?}");
    let arr: Value = serde_json::from_slice(&sum_json.stdout).unwrap();
    let items = arr.as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], "Spec");
    assert!(items[0]["estimatedBytes"].as_u64().unwrap() > 0);
    assert!(items[0].get("regions").is_none());

    let trunc_md = Command::new(bin)
        .args([path.to_str().unwrap(), "--max-bytes", "170"])
        .output()
        .unwrap();
    assert_eq!(trunc_md.status.code(), Some(0));
    let out_md = String::from_utf8(trunc_md.stdout).unwrap();
    assert!(out_md.contains("> Truncated: output stopped at "));
    assert!(out_md.contains(
        "run --summary, then --sheet NAME, or pass --max-bytes 0 and redirect to a file."
    ));
    let warn_md = String::from_utf8(trunc_md.stderr).unwrap();
    assert!(warn_md.contains("warning: output truncated"), "{warn_md}");

    let unlim_md = Command::new(bin)
        .args([path.to_str().unwrap(), "--max-bytes", "0"])
        .output()
        .unwrap();
    assert_eq!(unlim_md.status.code(), Some(0));
    assert!(unlim_md.stderr.is_empty());
    let full_text = String::from_utf8(unlim_md.stdout).unwrap();
    assert!(!full_text.contains("> Truncated:"));

    let full_json_out = Command::new(bin)
        .args([path.to_str().unwrap(), "--format", "json"])
        .output()
        .unwrap();
    let full_len = full_json_out.stdout.len();
    let trunc_json = Command::new(bin)
        .args([
            path.to_str().unwrap(),
            "--format",
            "json",
            "--max-bytes",
            &(full_len - 40).to_string(),
        ])
        .output()
        .unwrap();
    assert_eq!(trunc_json.status.code(), Some(0));
    let parsed: Value = serde_json::from_slice(&trunc_json.stdout).unwrap();
    assert_eq!(parsed["truncated"], true);
    assert_eq!(parsed["outputTruncated"], true);
    let warn_json = String::from_utf8(trunc_json.stderr).unwrap();
    assert!(
        warn_json.contains("warning: JSON output truncated"),
        "{warn_json}"
    );
}
