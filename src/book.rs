use super::{
    Result, invalid,
    package::Package,
    xml::{self, Document, Element},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MAX_STORED_CELLS: usize = 2_000_000;

pub(crate) struct Book {
    sheets: BTreeMap<String, Sheet>,
    styles: Document,
    shared: Vec<Element>,
    workbook: Document,
    ancillary: BTreeMap<String, Vec<u8>>,
}

struct Sheet {
    part: String,
    doc: Document,
    merged: Vec<Area>,
}

pub(crate) struct SheetPart<'a> {
    pub(crate) part: &'a str,
    pub(crate) doc: &'a Document,
    /// Merged areas as 1-based `(left, top, right, bottom)`.
    pub(crate) merged: Vec<(u32, u32, u32, u32)>,
}

fn attr_u32(e: &Element, name: &str, default: u32) -> Result<u32> {
    e.attrs.get(name).map_or(Ok(default), |s| {
        s.parse()
            .map_err(|_| invalid(format!("invalid numeric attribute {name}")))
    })
}

fn check_root(doc: &Document, name: &str) -> Result<()> {
    let root = doc.root().map_err(invalid)?;
    let key = root
        .name
        .rsplit_once(':')
        .map_or_else(|| "xmlns".to_string(), |(p, _)| format!("xmlns:{p}"));
    if root.local_name() != name || root.attrs.get(&key).map(String::as_str) != Some(MAIN) {
        return Err(invalid(format!("unsupported {name} XML namespace")));
    }
    fn stable(e: &Element, key: &str) -> bool {
        !e.attrs.iter().any(|(k, v)| {
            (k == key && v != MAIN) || (k.starts_with("xmlns") && k != key && v == MAIN)
        }) && e.elements().all(|child| stable(child, key))
    }
    if !stable(root, &key) {
        return Err(invalid(
            "namespace rebinding or multiple SpreadsheetML prefixes require native application",
        ));
    }
    Ok(())
}

fn target_path(s: &str) -> Result<String> {
    let path = if s.starts_with('/') {
        s.trim_start_matches('/').to_string()
    } else {
        format!("xl/{s}")
    };
    if path.contains('\\') || path.split('/').any(|s| s == ".." || s == ".") {
        return Err(invalid("unsupported relationship target path"));
    }
    Ok(path)
}

fn prefix(name: &str) -> Option<&str> {
    name.rsplit_once(':').map(|(p, _)| p)
}

fn check_namespace(doc: &Document, name: &str, uri: &str) -> Result<()> {
    let root = doc.root().map_err(invalid)?;
    let key = prefix(&root.name).map_or_else(|| "xmlns".into(), |p| format!("xmlns:{p}"));
    if root.local_name() != name || root.attrs.get(&key).map(String::as_str) != Some(uri) {
        return Err(invalid(format!("unsupported {name} namespace")));
    }
    fn stable(e: &Element, key: &str, uri: &str) -> bool {
        e.attrs.get(key).is_none_or(|v| v == uri) && e.elements().all(|c| stable(c, key, uri))
    }
    if !stable(root, &key, uri) {
        return Err(invalid(
            "relationship namespace rebinding requires native application",
        ));
    }
    Ok(())
}

fn relationship_id<'a>(root: &Element, link: &'a Element) -> Result<Option<&'a str>> {
    let mut result = None;
    for (key, value) in &link.attrs {
        if let Some((p, "id")) = key.rsplit_once(':') {
            let binding = format!("xmlns:{p}");
            let uri = link
                .attrs
                .get(&binding)
                .or_else(|| root.child("hyperlinks").and_then(|e| e.attrs.get(&binding)))
                .or_else(|| root.attrs.get(&binding));
            if uri.map(String::as_str) != Some(REL) {
                return Err(invalid(
                    "hyperlink relationship id has unsupported namespace",
                ));
            }
            if result.replace(value.as_str()).is_some() {
                return Err(invalid("multiple hyperlink relationship ids"));
            }
        }
    }
    Ok(result)
}

fn rel_path(part: &str) -> String {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    if dir.is_empty() {
        format!("_rels/{file}.rels")
    } else {
        format!("{dir}/_rels/{file}.rels")
    }
}

impl Book {
    pub(crate) fn load(pkg: &Package) -> Result<Self> {
        let workbook = pkg.xml("xl/workbook.xml")?;
        check_root(&workbook, "workbook")?;
        let rels = pkg.xml("xl/_rels/workbook.xml.rels")?;
        let mut relationships = BTreeMap::new();
        let mut style_path = None;
        let mut shared_path = None;
        for r in rels.root().map_err(invalid)?.elements() {
            if r.local_name() != "Relationship" {
                continue;
            }
            let id = r
                .attrs
                .get("Id")
                .ok_or_else(|| invalid("relationship missing Id"))?;
            if relationships.insert(id.clone(), r.clone()).is_some() {
                return Err(invalid("duplicate relationship Id"));
            }
            if let Some(t) = r.attrs.get("Type") {
                if t == &format!("{REL}/styles") {
                    style_path = Some(target_path(
                        r.attrs
                            .get("Target")
                            .ok_or_else(|| invalid("missing styles target"))?,
                    )?);
                }
                if t == &format!("{REL}/sharedStrings") {
                    shared_path = Some(target_path(
                        r.attrs
                            .get("Target")
                            .ok_or_else(|| invalid("missing SST target"))?,
                    )?);
                }
            }
        }
        let style_path = style_path
            .ok_or_else(|| invalid("a styles relationship is required for this capability"))?;
        let styles_doc = pkg.xml(&style_path)?;
        check_root(&styles_doc, "styleSheet")?;
        let shared = if let Some(path) = &shared_path {
            let d = pkg.xml(path)?;
            check_root(&d, "sst")?;
            d.root()
                .map_err(invalid)?
                .elements()
                .filter(|e| e.local_name() == "si")
                .cloned()
                .collect()
        } else {
            vec![]
        };
        let root = workbook.root().map_err(invalid)?;
        let sheet_list = root
            .child("sheets")
            .ok_or_else(|| invalid("missing sheets"))?;
        let mut sheets = BTreeMap::new();
        let mut cell_count = 0;
        for sheet in sheet_list.elements() {
            if sheet.local_name() != "sheet" {
                continue;
            }
            let name = sheet
                .attrs
                .get("name")
                .ok_or_else(|| invalid("sheet missing name"))?
                .clone();
            let id = sheet
                .attrs
                .iter()
                .find(|(k, _)| k.ends_with(":id"))
                .map(|(_, v)| v)
                .ok_or_else(|| invalid("sheet missing relationship Id"))?;
            let rel = relationships
                .get(id)
                .ok_or_else(|| invalid("sheet relationship missing"))?;
            if rel.attrs.get("TargetMode").is_some_and(|v| v == "External") {
                return Err(invalid("external sheet relationship"));
            }
            if rel.attrs.get("Type").map(String::as_str)
                != Some(format!("{REL}/worksheet").as_str())
            {
                return Err(invalid("only worksheet sheets are supported"));
            }
            let part = target_path(
                rel.attrs
                    .get("Target")
                    .ok_or_else(|| invalid("sheet target missing"))?,
            )?;
            let doc = pkg.xml(&part)?;
            check_root(&doc, "worksheet")?;
            let (s, sheet_cells) = Sheet::new(part, doc)?;
            cell_count += sheet_cells;
            if cell_count > MAX_STORED_CELLS {
                return Err(invalid(
                    "workbook exceeds 2000000 stored cells; split it or save only the sheets you need",
                ));
            }
            if sheets.insert(name, s).is_some() {
                return Err(invalid("duplicate sheet name"));
            }
        }
        let ancillary = pkg
            .parts
            .iter()
            .filter(|(p, _)| {
                (p.ends_with(".xml") || p.ends_with(".rels") || p.ends_with(".vml"))
                    && *p != "xl/workbook.xml"
                    && *p != &style_path
                    && Some(p.as_str()) != shared_path.as_deref()
                    && !sheets.values().any(|s| &s.part == *p)
            })
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        Ok(Self {
            sheets,
            styles: styles_doc,
            shared,
            workbook,
            ancillary,
        })
    }

    pub(crate) fn workbook_doc(&self) -> &Document {
        &self.workbook
    }

    pub(crate) fn styles_doc(&self) -> &Document {
        &self.styles
    }

    pub(crate) fn shared_items(&self) -> &[Element] {
        &self.shared
    }

    pub(crate) fn ancillary_part(&self, path: &str) -> Option<&[u8]> {
        self.ancillary.get(path).map(Vec::as_slice)
    }

    pub(crate) fn sheet_part(&self, name: &str) -> Option<SheetPart<'_>> {
        self.sheets.get(name).map(|s| SheetPart {
            part: &s.part,
            doc: &s.doc,
            merged: s
                .merged
                .iter()
                .map(|a| (a.left, a.top, a.right, a.bottom))
                .collect(),
        })
    }

    pub(crate) fn hyperlinks_at(&self, name: &str, cell: &str) -> Result<Value> {
        let sheet = self
            .sheets
            .get(name)
            .ok_or_else(|| invalid(format!("sheet not found: {name}")))?;
        let root = sheet.doc.root().map_err(invalid)?;
        let Some(links) = root.child("hyperlinks") else {
            return Ok(json!([]));
        };
        let pos = address(cell)?;
        let mut found = Vec::new();
        for link in links.elements() {
            let area = Area::parse_unbounded(
                link.attrs
                    .get("ref")
                    .ok_or_else(|| invalid("hyperlink ref missing"))?,
            )?;
            if !area.contains(pos) {
                continue;
            }
            let mut value = json!({
                "ref": area.reference(),
                "display": link.attrs.get("display"),
                "location": link.attrs.get("location"),
                "tooltip": link.attrs.get("tooltip"),
            });
            if let Some(id) = relationship_id(root, link)? {
                let rels = self.hyperlink_rels(sheet)?;
                let rel = rels
                    .root()
                    .map_err(invalid)?
                    .elements()
                    .find(|r| r.attrs.get("Id").is_some_and(|v| v == id))
                    .ok_or_else(|| invalid("hyperlink relationship missing"))?;
                if rel.attrs.get("Type").map(String::as_str)
                    != Some(format!("{REL}/hyperlink").as_str())
                {
                    return Err(invalid("hyperlink relationship has wrong type"));
                }
                value["target"] = json!(rel.attrs.get("Target"));
                value["targetMode"] = json!(rel.attrs.get("TargetMode"));
            }
            found.push(value);
        }
        Ok(json!(found))
    }

    fn hyperlink_rels(&self, sheet: &Sheet) -> Result<Document> {
        let path = rel_path(&sheet.part);
        let doc = if let Some(bytes) = self.ancillary.get(&path) {
            xml::parse(
                std::str::from_utf8(bytes).map_err(|_| invalid("non UTF-8 XML is unsupported"))?,
            )
            .map_err(invalid)?
        } else {
            xml::parse(&format!(r#"<Relationships xmlns="{PACKAGE_REL}"/>"#)).map_err(invalid)?
        };
        check_namespace(&doc, "Relationships", PACKAGE_REL)?;
        let root = doc.root().map_err(invalid)?;
        let mut ids = BTreeSet::new();
        for r in root.elements() {
            if r.local_name() != "Relationship"
                || !ids.insert(
                    r.attrs
                        .get("Id")
                        .ok_or_else(|| invalid("relationship Id missing"))?,
                )
                || !r.attrs.contains_key("Target")
                || !r.attrs.contains_key("Type")
            {
                return Err(invalid("invalid or duplicate sheet relationship"));
            }
        }
        Ok(doc)
    }
}

impl Sheet {
    fn new(part: String, doc: Document) -> Result<(Self, usize)> {
        let root = doc.root().map_err(invalid)?;
        let data = root
            .child("sheetData")
            .ok_or_else(|| invalid("sheetData missing"))?;
        let mut cell_count = 0usize;
        let mut last_row = 0;
        for row in data.elements() {
            if row.local_name() != "row" {
                return Err(invalid("unsupported sheetData child"));
            }
            let r = attr_u32(row, "r", 0)?;
            if r <= last_row || r > 1_048_576 {
                return Err(invalid("rows must have unique ordered explicit indexes"));
            }
            last_row = r;
            let mut last_col = 0;
            for cell in row.elements() {
                if cell.local_name() != "c" {
                    continue;
                }
                let reference = cell
                    .attrs
                    .get("r")
                    .ok_or_else(|| invalid("cell reference missing"))?;
                let pos = address(reference)?;
                if pos.1 != r || pos.0 <= last_col {
                    return Err(invalid(
                        "cells must have unique ordered explicit references",
                    ));
                }
                last_col = pos.0;
                cell_count += 1;
                if cell_count > MAX_STORED_CELLS {
                    return Err(invalid("worksheet exceeds 2000000 stored cells"));
                }
            }
        }
        if let Some(cols) = root.child("cols") {
            let mut last = 0;
            for c in cols.elements() {
                let a = attr_u32(c, "min", 0)?;
                let b = attr_u32(c, "max", 0)?;
                if a == 0 || a <= last || a > b || b > 16384 {
                    return Err(invalid("overlapping/unsorted/invalid column spans"));
                }
                last = b;
            }
        }
        let merged = root.child("mergeCells").map_or(Ok(vec![]), |m| {
            m.elements()
                .map(|e| {
                    Area::parse_unbounded(
                        e.attrs
                            .get("ref")
                            .ok_or_else(|| invalid("merge reference missing"))?,
                    )
                })
                .collect::<Result<Vec<_>>>()
        })?;
        Ok((Self { part, doc, merged }, cell_count))
    }
}

pub(crate) fn numfmt(root: &Element, id: usize) -> Value {
    root.child("numFmts")
        .and_then(|x| {
            x.elements().find(|x| {
                x.attrs
                    .get("numFmtId")
                    .and_then(|s| s.parse::<usize>().ok())
                    == Some(id)
            })
        })
        .map_or_else(
            || json!({"builtInId": id}),
            |x| json!({"formatCode": x.attrs.get("formatCode")}),
        )
}

#[derive(Clone, Copy)]
struct Area {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Area {
    fn parse_unbounded(s: &str) -> Result<Self> {
        let (a, b) = s.split_once(':').map_or((s, s), |(a, b)| (a, b));
        let (left, top) = address(a)?;
        let (right, bottom) = address(b)?;
        if left > right || top > bottom {
            return Err(invalid("range must run top-left to bottom-right"));
        }
        Ok(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    fn contains(self, (c, r): (u32, u32)) -> bool {
        c >= self.left && c <= self.right && r >= self.top && r <= self.bottom
    }

    fn reference(self) -> String {
        format!(
            "{}{}:{}{}",
            column_name(self.left),
            self.top,
            column_name(self.right),
            self.bottom
        )
    }
}

fn address(s: &str) -> Result<(u32, u32)> {
    let split = s
        .bytes()
        .position(|b| !b.is_ascii_uppercase())
        .ok_or_else(|| invalid("cell requires row number"))?;
    let c = column_number(&s[..split])?;
    let row = &s[split..];
    if row.is_empty() || row.starts_with('0') || !row.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid cell reference"));
    }
    let r = row
        .parse::<u32>()
        .map_err(|_| invalid("invalid cell row"))?;
    if r == 0 || r > 1_048_576 {
        return Err(invalid("cell outside Excel row bounds"));
    }
    Ok((c, r))
}

fn column_number(s: &str) -> Result<u32> {
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(invalid("column must be A through XFD"));
    }
    let n = s.bytes().fold(0, |n, b| n * 26 + (b - b'A' + 1) as u32);
    if n > 16384 {
        return Err(invalid("column beyond XFD"));
    }
    Ok(n)
}

pub(crate) fn column_name(mut n: u32) -> String {
    let mut s = Vec::new();
    while n > 0 {
        n -= 1;
        s.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    s.into_iter().rev().collect()
}
