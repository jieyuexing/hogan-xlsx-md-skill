//! Read-only extraction of floating shapes and legacy comments anchored to a
//! worksheet. `<mc:AlternateContent>` expands exactly one branch so that the
//! Choice/Fallback copies of a shape are never reported twice.
use super::{
    Result,
    book::{Book, column_name},
    invalid,
    xml::{self, Element},
};

pub(crate) struct Callout {
    pub(crate) id: String,
    /// 1-based worksheet row and column of the anchor cell.
    pub(crate) anchor_row: u32,
    pub(crate) anchor_col: u32,
    pub(crate) anchor_ref: String,
    pub(crate) shape_type: String,
    pub(crate) text: String,
}

/// Shapes from every drawing part, then comments, in relationship order.
pub(crate) fn sheet_callouts(book: &Book, part: &str, sheet_index: usize) -> Result<Vec<Callout>> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(rels) = book.ancillary_part(&format!("{dir}/_rels/{file}.rels")) else {
        return Ok(vec![]);
    };
    let rels = parse(rels)?;
    let mut drawings = Vec::new();
    let mut comments = Vec::new();
    for rel in rels.root().map_err(invalid)?.elements() {
        if rel.attrs.get("TargetMode").is_some_and(|m| m == "External") {
            continue;
        }
        let (Some(kind), Some(target)) = (rel.attrs.get("Type"), rel.attrs.get("Target")) else {
            continue;
        };
        let Some(path) = resolve(dir, target) else {
            continue;
        };
        if kind.ends_with("/drawing") {
            drawings.push(path);
        } else if kind.ends_with("/comments") {
            comments.push(path);
        }
    }
    let mut found = Vec::new();
    for path in &drawings {
        if let Some(bytes) = book.ancillary_part(path) {
            drawing_shapes(parse(bytes)?.root().map_err(invalid)?, &mut found);
        }
    }
    for path in &comments {
        if let Some(bytes) = book.ancillary_part(path) {
            comment_texts(parse(bytes)?.root().map_err(invalid)?, &mut found);
        }
    }
    Ok(found
        .into_iter()
        .enumerate()
        .map(|(i, (row, col, shape_type, text))| Callout {
            id: format!("{sheet_index}:c{i}"),
            anchor_row: row,
            anchor_col: col,
            anchor_ref: format!("{}{row}", column_name(col)),
            shape_type,
            text,
        })
        .collect())
}

pub(crate) fn parse(bytes: &[u8]) -> Result<xml::Document> {
    xml::parse(std::str::from_utf8(bytes).map_err(|_| invalid("non UTF-8 XML is unsupported"))?)
        .map_err(invalid)
}

/// Resolves a package-internal relationship target against the source part directory.
pub(crate) fn resolve(dir: &str, target: &str) -> Option<String> {
    if target.contains(':') {
        return None;
    }
    let joined = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_owned(),
        None => format!("{dir}/{target}"),
    };
    let mut parts = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}

/// First child with the given local name, ignoring namespace prefixes.
pub(crate) fn kid<'a>(e: &'a Element, local: &str) -> Option<&'a Element> {
    e.elements().find(|c| c.local_name() == local)
}

fn descendants<'a>(e: &'a Element, local: &str, out: &mut Vec<&'a Element>) {
    for c in e.elements() {
        if c.local_name() == local {
            out.push(c);
        }
        descendants(c, local, out);
    }
}

/// Children with each `<mc:AlternateContent>` replaced by one branch: Choice
/// when it holds a shape (or there is no Fallback), otherwise Fallback.
fn resolved_children(node: &Element) -> Vec<&Element> {
    let mut out = Vec::new();
    for e in node.elements() {
        if e.local_name() != "AlternateContent" {
            out.push(e);
            continue;
        }
        let choice = kid(e, "Choice");
        let fallback = kid(e, "Fallback");
        let has_shape = choice.is_some_and(|c| {
            let mut shapes = Vec::new();
            descendants(c, "sp", &mut shapes);
            !shapes.is_empty()
        });
        if let Some(branch) = if has_shape || fallback.is_none() {
            choice
        } else {
            fallback
        } {
            out.extend(resolved_children(branch));
        }
    }
    out
}

fn shapes_in<'a>(node: &'a Element, out: &mut Vec<&'a Element>) {
    for e in resolved_children(node) {
        if e.local_name() == "sp" {
            out.push(e);
        } else {
            shapes_in(e, out);
        }
    }
}

fn number(e: Option<&Element>) -> u32 {
    e.and_then(|e| e.text().trim().parse().ok()).unwrap_or(0)
}

type Found = Vec<(u32, u32, String, String)>;

fn drawing_shapes(root: &Element, found: &mut Found) {
    for anchor in resolved_children(root) {
        if !["twoCellAnchor", "oneCellAnchor", "absoluteAnchor"].contains(&anchor.local_name()) {
            continue;
        }
        // Drawing anchors are 0-based; absoluteAnchor has no cell and maps to A1.
        let from = kid(anchor, "from");
        let row = number(from.and_then(|f| kid(f, "row"))) + 1;
        let col = number(from.and_then(|f| kid(f, "col"))) + 1;
        let mut shapes = Vec::new();
        shapes_in(anchor, &mut shapes);
        for sp in shapes {
            let text = shape_text(sp);
            if text.is_empty() {
                continue;
            }
            let mut geometry = Vec::new();
            descendants(sp, "prstGeom", &mut geometry);
            let preset = geometry
                .first()
                .and_then(|g| g.attrs.get("prst"))
                .map_or("", String::as_str);
            let text_box = kid(sp, "nvSpPr")
                .and_then(|n| kid(n, "cNvSpPr"))
                .and_then(|c| c.attrs.get("txBox"))
                .is_some_and(|v| v == "1" || v == "true");
            let shape_type = if preset.to_ascii_lowercase().contains("callout") {
                "callout"
            } else if text_box {
                "textbox"
            } else if preset.is_empty() {
                "shape"
            } else {
                preset
            };
            found.push((row, col, shape_type.to_owned(), text));
        }
    }
}

fn shape_text(sp: &Element) -> String {
    let Some(body) = kid(sp, "txBody") else {
        return String::new();
    };
    let lines: Vec<String> = body
        .elements()
        .filter(|p| p.local_name() == "p")
        .map(|p| {
            let mut runs = Vec::new();
            descendants(p, "t", &mut runs);
            runs.iter().map(|t| t.text()).collect()
        })
        .collect();
    let mut text = lines.join("\n");
    while text.contains("\n\n") {
        text = text.replace("\n\n", "\n");
    }
    text.trim().to_owned()
}

fn comment_texts(root: &Element, found: &mut Found) {
    let mut comments = Vec::new();
    descendants(root, "comment", &mut comments);
    for comment in comments {
        let (col, row) = comment
            .attrs
            .get("ref")
            .and_then(|r| cell_position(r))
            .unwrap_or((1, 1));
        // Rich comment text: direct <t> and <r>/<t>; phonetic <rPh> is skipped.
        let text: String = kid(comment, "text")
            .map(|t| {
                t.elements()
                    .filter_map(|e| match e.local_name() {
                        "t" => Some(e.text()),
                        "r" => Some(
                            e.elements()
                                .filter(|t| t.local_name() == "t")
                                .map(Element::text)
                                .collect(),
                        ),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let text = text.trim();
        if !text.is_empty() {
            found.push((row, col, "comment".into(), text.to_owned()));
        }
    }
}

/// 1-based `(column, row)` of an `A1`/`$A$1` reference.
pub(crate) fn cell_position(reference: &str) -> Option<(u32, u32)> {
    let reference = reference.split(':').next()?.replace('$', "");
    let split = reference.find(|c: char| !c.is_ascii_alphabetic())?;
    let (letters, digits) = reference.split_at(split);
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let col = letters.bytes().fold(0u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    let row = digits.parse().ok().filter(|r| *r > 0)?;
    Some((col, row))
}
