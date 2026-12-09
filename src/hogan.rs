//! Read-only "hogan" view: rebuilds 方眼紙 (grid-paper) layouts into logical
//! tables, key/value blocks and notes, plus floating shapes and comments.
//! Heuristic by design: only stored text, borders, a non-white fill flag,
//! bold/strike and merges are used; no colour semantics, no rendering.
use super::{
    Result,
    book::{Book, column_name, numfmt},
    drawings::{self, Callout, kid},
    invalid,
    xml::Element,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const MAX_GRID_CELLS: usize = 16_000_000;

#[derive(Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    #[default]
    Markdown,
    Json,
}
#[derive(Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum StrikeMode {
    #[default]
    Strip,
    Mark,
    Keep,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub sheets: Vec<String>,
    pub format: Format,
    pub strike: StrikeMode,
    pub include_hidden: bool,
    pub include_callouts: bool,
    pub include_formulas: bool,
    pub max_bytes: Option<u64>,
    pub max_expanded_bytes: Option<u64>,
    pub max_output_bytes: Option<usize>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            sheets: Vec::new(),
            format: Format::Markdown,
            strike: StrikeMode::Strip,
            include_hidden: false,
            include_callouts: true,
            include_formulas: false,
            max_bytes: None,
            max_expanded_bytes: None,
            max_output_bytes: None,
        }
    }
}

// ---------- styles ----------

#[derive(Clone, Copy, Default, PartialEq)]
enum NumKind {
    #[default]
    Number,
    Date,
    Time,
    Percent,
}
#[derive(Clone, Copy)]
struct Weekday {
    japanese: bool,
    long: bool,
    dateless: bool,
}
#[derive(Clone, Copy, Default)]
struct Xf {
    bold: bool,
    strike: bool,
    fill: bool,
    border: bool,
    num: NumKind,
    weekday: Option<Weekday>,
}

fn flag(e: Option<&Element>) -> bool {
    e.is_some_and(|e| {
        e.attrs
            .get("val")
            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
    })
}
fn index(e: &Element, name: &str) -> usize {
    e.attrs.get(name).and_then(|v| v.parse().ok()).unwrap_or(0)
}
fn records<'a>(root: &'a Element, collection: &str, item: &str) -> Vec<&'a Element> {
    kid(root, collection).map_or_else(Vec::new, |c| {
        c.elements().filter(|e| e.local_name() == item).collect()
    })
}

/// Warm yellow/red/pink highlight fills (revision or alert rows in specs) must
/// not be mistaken for table headers or KV keys, which would split a table mid-body.
fn is_highlight_rgb(rgb: &str) -> bool {
    let hex = rgb.trim();
    if hex.len() < 6 {
        return false;
    }
    let Ok(n) = u32::from_str_radix(&hex[hex.len() - 6..], 16) else {
        return false;
    };
    let (r, g, b) = (
        ((n >> 16) & 255) as i32,
        ((n >> 8) & 255) as i32,
        (n & 255) as i32,
    );
    r >= 220 && r - b >= 24 && ((g >= 180 && b <= 215 && r >= g) || r - g >= 24)
}

/// Theme colours in `theme` attribute order (lt1, dk1, lt2, dk2, accent1..6,
/// hlink, folHlink) from the workbook's theme part; Office defaults otherwise.
fn theme_palette(book: &Book) -> Vec<u32> {
    const NAMES: [&str; 12] = [
        "lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ];
    const OFFICE: [u32; 12] = [
        0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5,
        0x70AD47, 0x0563C1, 0x954F72,
    ];
    let path = book
        .ancillary_part("xl/_rels/workbook.xml.rels")
        .and_then(|b| drawings::parse(b).ok())
        .and_then(|rels| {
            let root = rels.root().ok()?;
            root.elements()
                .find(|e| e.attrs.get("Type").is_some_and(|t| t.ends_with("/theme")))
                .and_then(|e| drawings::resolve("xl", e.attrs.get("Target")?))
        })
        .unwrap_or_else(|| "xl/theme/theme1.xml".into());
    let theme = book
        .ancillary_part(&path)
        .and_then(|b| drawings::parse(b).ok());
    let scheme = theme.as_ref().and_then(|d| {
        let elements = kid(d.root().ok()?, "themeElements")?;
        kid(elements, "clrScheme")
    });
    NAMES
        .iter()
        .zip(OFFICE)
        .map(|(name, office)| {
            scheme
                .and_then(|s| kid(s, name)?.elements().next())
                .and_then(|c| c.attrs.get("lastClr").or_else(|| c.attrs.get("val")))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .unwrap_or(office)
        })
        .collect()
}

/// Applies an OOXML `tint` (HSL lightness shift, hue and saturation kept).
fn tinted(rgb: u32, tint: f64) -> u32 {
    let ch = [16, 8, 0].map(|s| ((rgb >> s) & 255) as f64 / 255.0);
    let (max, min) = ch
        .iter()
        .fold((0.0f64, 1.0f64), |(a, b), &v| (a.max(v), b.min(v)));
    let l = (max + min) / 2.0;
    let lt = if tint < 0.0 {
        l * (1.0 + tint)
    } else {
        l * (1.0 - tint) + tint
    };
    let span = |l: f64| 1.0 - (2.0 * l - 1.0).abs();
    let k = if span(l) > 0.0 {
        span(lt) / span(l)
    } else {
        0.0
    };
    ch.iter().fold(0, |n, v| {
        n << 8 | ((lt + (v - l) * k) * 255.0).round().clamp(0.0, 255.0) as u32
    })
}

/// Visible, non-white header/key background fill (excluding yellow/red highlight
/// fills, explicit or theme-resolved, so revision rows do not split tables).
fn has_nonwhite_fill(fill: &Element, palette: &[u32]) -> bool {
    let visible = |c: &Element| {
        if let Some(rgb) = c.attrs.get("rgb") {
            return !rgb.to_ascii_uppercase().ends_with("FFFFFF") && !is_highlight_rgb(rgb);
        }
        if let Some(theme) = c.attrs.get("theme") {
            let tint: f64 = c
                .attrs
                .get("tint")
                .and_then(|t| t.parse().ok())
                .unwrap_or(0.0);
            let highlight = theme
                .parse::<usize>()
                .ok()
                .and_then(|i| palette.get(i))
                .is_some_and(|&rgb| is_highlight_rgb(&format!("{:06X}", tinted(rgb, tint))));
            return (theme != "0" || tint < -0.015) && !highlight;
        }
        c.attrs
            .get("indexed")
            .and_then(|i| i.parse::<u32>().ok())
            .is_some_and(|i| i < 64 && !matches!(i, 1 | 2 | 5 | 9 | 10 | 13 | 26 | 29 | 43 | 45))
    };
    if let Some(pattern) = kid(fill, "patternFill") {
        let kind = pattern.attrs.get("patternType").map(String::as_str);
        if matches!(kind, None | Some("none")) {
            return false;
        }
        let color = kid(pattern, "fgColor").or_else(|| {
            (kind != Some("solid"))
                .then(|| kid(pattern, "bgColor"))
                .flatten()
        });
        return color.is_some_and(visible);
    }
    kid(fill, "gradientFill")
        .and_then(|g| kid(g, "stop"))
        .and_then(|s| kid(s, "color"))
        .is_some_and(visible)
}

/// Format code without quoted literals, bracketed sections and escapes.
fn bare_format(code: &str) -> String {
    let mut out = String::new();
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for d in chars.by_ref() {
                    if d == '"' {
                        break;
                    }
                }
            }
            '[' => {
                for d in chars.by_ref() {
                    if d == ']' {
                        break;
                    }
                }
            }
            '\\' => {
                chars.next();
            }
            c => out.push(c),
        }
    }
    out
}
fn num_kind(id: usize, code: Option<&str>) -> NumKind {
    match id {
        18..=21 | 45..=47 => return NumKind::Time,
        14..=17 | 22 | 27..=36 | 50..=58 => return NumKind::Date,
        9 | 10 => return NumKind::Percent,
        _ => {}
    }
    let Some(code) = code else {
        return NumKind::Number;
    };
    let bare = bare_format(code).to_ascii_lowercase();
    if bare.contains('%') {
        NumKind::Percent
    } else if bare.contains(['y', 'd']) || bare.contains("aaa") {
        NumKind::Date
    } else if bare.contains(['h', 's']) {
        NumKind::Time
    } else {
        NumKind::Number
    }
}
/// `aaa`=土, `aaaa`=土曜日, `ddd`=Sat, `dddd`=Saturday; dateless when the
/// format has no other year/month/day token.
fn weekday_format(code: Option<&str>) -> Option<Weekday> {
    let bare: Vec<char> = bare_format(code?).to_ascii_lowercase().chars().collect();
    let mut token = None;
    let mut rest = String::new();
    let mut i = 0;
    while i < bare.len() {
        let c = bare[i];
        let run = bare[i..].iter().take_while(|&&d| d == c).count();
        if (c == 'a' || c == 'd') && run >= 3 {
            token.get_or_insert((c, run));
        } else {
            rest.extend(&bare[i..i + run]);
        }
        i += run;
    }
    let (c, run) = token?;
    Some(Weekday {
        japanese: c == 'a',
        long: run > 3,
        dateless: !rest.contains(['y', 'm', 'd']),
    })
}
fn parse_styles(book: &Book) -> Result<Vec<Xf>> {
    let root = book.styles_doc().root().map_err(invalid)?;
    let fonts: Vec<_> = records(root, "fonts", "font")
        .into_iter()
        .map(|f| (flag(kid(f, "b")), flag(kid(f, "strike"))))
        .collect();
    let palette = theme_palette(book);
    let fills: Vec<_> = records(root, "fills", "fill")
        .into_iter()
        .map(|f| has_nonwhite_fill(f, &palette))
        .collect();
    let borders: Vec<_> = records(root, "borders", "border")
        .into_iter()
        .map(|b| {
            ["left", "right", "top", "bottom", "start", "end"]
                .iter()
                .any(|side| {
                    kid(b, side)
                        .and_then(|e| e.attrs.get("style"))
                        .is_some_and(|s| s != "none")
                })
        })
        .collect();
    let xfs: Vec<_> = records(root, "cellXfs", "xf")
        .into_iter()
        .map(|xf| {
            let (bold, strike) = fonts.get(index(xf, "fontId")).copied().unwrap_or_default();
            let id = index(xf, "numFmtId");
            let format = numfmt(root, id);
            let code = format["formatCode"].as_str();
            Xf {
                bold,
                strike,
                fill: fills.get(index(xf, "fillId")).copied().unwrap_or(false),
                border: borders.get(index(xf, "borderId")).copied().unwrap_or(false),
                num: num_kind(id, code),
                weekday: weekday_format(code),
            }
        })
        .collect();
    Ok(if xfs.is_empty() {
        vec![Xf::default()]
    } else {
        xfs
    })
}

// ---------- values ----------

/// Decodes OOXML `_xHHHH_` escapes.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find("_x") {
        let tail = &rest[at + 2..];
        let code = tail
            .get(..5)
            .filter(|t| t.ends_with('_') && t[..4].bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|t| u32::from_str_radix(&t[..4], 16).ok())
            .and_then(char::from_u32);
        out.push_str(&rest[..at]);
        match code {
            Some(c) => {
                out.push(c);
                rest = &tail[5..];
            }
            None => {
                out.push_str("_x");
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}
/// Rich text runs from `<si>`/`<is>`: direct `<t>` and `<r>/<t>`, skipping
/// phonetic `<rPh>`. `None` strike means the cell style is inherited.
fn rich_runs(item: &Element) -> Vec<(String, Option<bool>)> {
    item.elements()
        .filter_map(|e| match e.local_name() {
            "t" => Some((unescape(&e.text()), None)),
            "r" => Some((
                unescape(
                    &e.elements()
                        .filter(|t| t.local_name() == "t")
                        .map(Element::text)
                        .collect::<String>(),
                ),
                kid(e, "rPr").map(|p| flag(kid(p, "strike"))),
            )),
            _ => None,
        })
        .collect()
}
const WEEKDAYS_JA: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
const WEEKDAYS_EN: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}
fn serial_date(serial: f64, kind: NumKind, date1904: bool, weekday: Option<Weekday>) -> String {
    let ms = ((serial + if date1904 { 1462.0 } else { 0.0 }) * 86_400_000.0).round() as i64;
    // Serial 0 is 1899-12-30, which is 25569 days before the Unix epoch.
    let days = ms.div_euclid(86_400_000) - 25_569;
    let clock = ms.rem_euclid(86_400_000) / 1000;
    let (y, m, d) = civil(days);
    let day = format!("{y:04}-{m:02}-{d:02}");
    if let Some(w) = weekday {
        let i = (days + 4).rem_euclid(7) as usize;
        let name = match (w.japanese, w.long) {
            (true, false) => WEEKDAYS_JA[i].to_owned(),
            (true, true) => format!("{}曜日", WEEKDAYS_JA[i]),
            (false, false) => WEEKDAYS_EN[i][..3].to_owned(),
            (false, true) => WEEKDAYS_EN[i].to_owned(),
        };
        return if w.dateless {
            name
        } else {
            format!("{day}({name})")
        };
    }
    let (h, min, s) = (clock / 3600, clock / 60 % 60, clock % 60);
    let time = if s == 0 {
        format!("{h:02}:{min:02}")
    } else {
        format!("{h:02}:{min:02}:{s:02}")
    };
    match kind {
        NumKind::Time if serial < 1.0 => time,
        _ if serial.fract() != 0.0 => format!("{day} {time}"),
        _ => day,
    }
}
fn significant(n: f64, digits: usize) -> String {
    format!("{n:.*e}", digits - 1)
        .parse::<f64>()
        .unwrap_or(n)
        .to_string()
}
fn format_number(raw: &str, xf: &Xf, date1904: bool) -> String {
    match raw.trim().parse::<f64>() {
        Ok(n) if n.is_finite() => match xf.num {
            NumKind::Date | NumKind::Time => serial_date(n, xf.num, date1904, xf.weekday),
            NumKind::Percent => format!("{}%", significant(n * 100.0, 12)),
            NumKind::Number => significant(n, 15),
        },
        _ => raw.to_owned(),
    }
}

// ---------- worksheet ----------

#[derive(Default)]
struct Cell {
    text: String,
    /// Run text and strike, adjacent same-strike runs merged.
    runs: Vec<(String, bool)>,
    formula: Option<String>,
    bold: bool,
    strike: bool,
    fill: bool,
    border: bool,
    link: Option<String>,
}
struct Parsed {
    cells: BTreeMap<(usize, usize), Cell>,
    raw_rows: usize,
    raw_cols: usize,
    hidden_rows: BTreeSet<u32>,
}
struct Context<'a> {
    book: &'a Book,
    xfs: Vec<Xf>,
    date1904: bool,
    opts: &'a Options,
}

fn external_link(links: &Value) -> Option<String> {
    links
        .as_array()?
        .iter()
        .rev()
        .filter(|l| l["targetMode"] == "External")
        .filter_map(|l| l["target"].as_str().map(str::trim))
        .find(|t| {
            let lower = t.to_ascii_lowercase();
            lower.starts_with("http://") || lower.starts_with("https://")
        })
        .map(str::to_owned)
}

fn parse_sheet(
    ctx: &Context<'_>,
    name: &str,
    root: &Element,
    merged: &[(usize, usize, usize, usize)],
) -> Parsed {
    let mut cells = BTreeMap::new();
    let mut hidden_rows = BTreeSet::new();
    let (mut raw_rows, mut raw_cols) = (0, 0);
    let has_links = kid(root, "hyperlinks").is_some();
    let rows = kid(root, "sheetData").map_or_else(Vec::new, |d| d.elements().collect());
    for row in rows {
        let number: u32 = row.attrs.get("r").and_then(|r| r.parse().ok()).unwrap_or(0);
        let hidden = row
            .attrs
            .get("hidden")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        // Skipped rows keep their numbers so merges, comments and links stay aligned.
        if hidden && !ctx.opts.include_hidden {
            hidden_rows.insert(number);
            continue;
        }
        for c in row.elements().filter(|e| e.local_name() == "c") {
            let Some((col, r)) = c.attrs.get("r").and_then(|r| drawings::cell_position(r)) else {
                continue;
            };
            let xf = ctx.xfs.get(index(c, "s")).copied().unwrap_or(ctx.xfs[0]);
            let value = kid(c, "v").map(Element::text).filter(|v| !v.is_empty());
            let formula = kid(c, "f").map(Element::text).filter(|f| !f.is_empty());
            let runs = match (c.attrs.get("t").map_or("n", String::as_str), &value) {
                ("s", Some(v)) => v
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| ctx.book.shared_items().get(i))
                    .map(rich_runs)
                    .unwrap_or_default(),
                ("inlineStr", _) => kid(c, "is").map(rich_runs).unwrap_or_default(),
                (_, None) => vec![],
                ("b", Some(v)) => vec![((if v == "1" { "TRUE" } else { "FALSE" }).into(), None)],
                ("str" | "e" | "d", Some(v)) => vec![(unescape(v), None)],
                (_, Some(v)) => vec![(format_number(v, &xf, ctx.date1904), None)],
            };
            let mut merged_runs: Vec<(String, bool)> = Vec::new();
            for (text, strike) in runs.into_iter().filter(|(t, _)| !t.is_empty()) {
                let strike = strike.unwrap_or(xf.strike);
                match merged_runs.last_mut() {
                    Some(last) if last.1 == strike => last.0.push_str(&text),
                    _ => merged_runs.push((text, strike)),
                }
            }
            let text: String = merged_runs.iter().map(|(t, _)| t.as_str()).collect();
            if text.is_empty() && formula.is_none() && !xf.border && !xf.fill {
                continue;
            }
            let link = (has_links && !text.trim().is_empty())
                .then(|| {
                    let reference = format!("{}{r}", column_name(col));
                    ctx.book.hyperlinks_at(name, &reference).ok()
                })
                .flatten()
                .as_ref()
                .and_then(external_link);
            let (r, col) = (r as usize - 1, col as usize - 1);
            raw_rows = raw_rows.max(r + 1);
            raw_cols = raw_cols.max(col + 1);
            cells.insert(
                (r, col),
                Cell {
                    strike: xf.strike
                        || (!merged_runs.is_empty() && merged_runs.iter().all(|r| r.1)),
                    text,
                    runs: merged_runs,
                    formula,
                    bold: xf.bold,
                    fill: xf.fill,
                    border: xf.border,
                    link,
                },
            );
        }
    }
    for &(_, _, r1, c1) in merged {
        raw_rows = raw_rows.max(r1 + 1);
        raw_cols = raw_cols.max(c1 + 1);
    }
    Parsed {
        cells,
        raw_rows,
        raw_cols,
        hidden_rows,
    }
}

// ---------- grid ----------

struct Master {
    r: usize,
    c: usize,
    r1: usize,
    c1: usize,
    cell: usize,
    text: bool,
}
struct Grid {
    cols: usize,
    cells: Vec<Cell>,
    masters: Vec<Master>,
    cover: HashMap<(usize, usize), usize>,
    text_occ: Vec<bool>,
    border_occ: Vec<bool>,
    by_row: Vec<Vec<usize>>,
}

impl Grid {
    /// The analysed grid is bounded by text/border cells and merges anchored on them.
    fn new(
        stored: BTreeMap<(usize, usize), Cell>,
        merged: &[(usize, usize, usize, usize)],
    ) -> Result<Self> {
        let marked = |c: &Cell| !c.text.trim().is_empty() || c.border;
        let (mut rows, mut cols) = (0, 0);
        for (&(r, c), cell) in &stored {
            if marked(cell) {
                rows = rows.max(r + 1);
                cols = cols.max(c + 1);
            }
        }
        for &(r0, c0, r1, c1) in merged {
            if stored.get(&(r0, c0)).is_some_and(marked) {
                rows = rows.max(r1 + 1);
                cols = cols.max(c1 + 1);
            }
        }
        if rows.saturating_mul(cols) > MAX_GRID_CELLS {
            return Err(invalid("worksheet layout exceeds 16000000 grid cells"));
        }
        let mut cells = Vec::new();
        let mut at = HashMap::new();
        for (pos, cell) in stored {
            if pos.0 < rows && pos.1 < cols {
                at.insert(pos, cells.len());
                cells.push(cell);
            }
        }
        let mut masters = Vec::new();
        let mut cover = HashMap::new();
        for &(r0, c0, r1, c1) in merged {
            if r0 >= rows || c0 >= cols {
                continue;
            }
            let cell = at.get(&(r0, c0)).copied().unwrap_or_else(|| {
                cells.push(Cell::default());
                cells.len() - 1
            });
            let (r1, c1) = (r1.min(rows - 1), c1.min(cols - 1));
            for r in r0..=r1 {
                for c in c0..=c1 {
                    cover.insert((r, c), masters.len());
                }
            }
            masters.push(Master {
                r: r0,
                c: c0,
                r1,
                c1,
                cell,
                text: false,
            });
        }
        for (&pos, &cell) in &at {
            if cover.contains_key(&pos) {
                continue;
            }
            cover.insert(pos, masters.len());
            masters.push(Master {
                r: pos.0,
                c: pos.1,
                r1: pos.0,
                c1: pos.1,
                cell,
                text: false,
            });
        }
        let mut text_occ = vec![false; rows * cols];
        let mut border_occ = vec![false; rows * cols];
        let mut by_row = vec![Vec::new(); rows];
        for (i, m) in masters.iter_mut().enumerate() {
            m.text = !cells[m.cell].text.trim().is_empty();
            for r in m.r..=m.r1 {
                for c in m.c..=m.c1 {
                    text_occ[r * cols + c] |= m.text;
                    let own = at
                        .get(&(r, c))
                        .map_or(cells[m.cell].border, |&i| cells[i].border);
                    border_occ[r * cols + c] |= own;
                }
            }
            by_row[m.r].push(i);
        }
        for list in &mut by_row {
            list.sort_by_key(|&i| masters[i].c);
        }
        Ok(Self {
            cols,
            cells,
            masters,
            cover,
            text_occ,
            border_occ,
            by_row,
        })
    }
    fn rows(&self) -> usize {
        self.by_row.len()
    }
    fn any(occ: &[bool], cols: usize, r0: usize, r1: usize, c0: usize, c1: usize) -> bool {
        (r0..=r1).any(|r| occ[r * cols + c0..=r * cols + c1].iter().any(|&x| x))
    }
    fn any_text(&self, r0: usize, r1: usize, c0: usize, c1: usize) -> bool {
        Self::any(&self.text_occ, self.cols, r0, r1, c0, c1)
    }
    fn any_border(&self, r0: usize, r1: usize, c0: usize, c1: usize) -> bool {
        Self::any(&self.border_occ, self.cols, r0, r1, c0, c1)
    }
    fn used(&self, r0: usize, r1: usize, c0: usize, c1: usize) -> bool {
        self.any_text(r0, r1, c0, c1) || self.any_border(r0, r1, c0, c1)
    }
    fn cell(&self, m: usize) -> &Cell {
        &self.cells[self.masters[m].cell]
    }
    fn text_masters(&self, r: usize, c0: usize, c1: usize) -> Vec<usize> {
        self.by_row[r]
            .iter()
            .copied()
            .filter(|&i| {
                let m = &self.masters[i];
                m.c >= c0 && m.c <= c1 && m.text
            })
            .collect()
    }
    fn covering(&self, r: usize, c: usize) -> Option<usize> {
        self.cover.get(&(r, c)).copied()
    }
}

// ---------- header heuristics ----------

/// Key/value labels such as 「領域名：」 are row labels, never column headers.
fn kv_label(text: &str) -> bool {
    let t = text.trim();
    t.ends_with([':', '：']) || text.contains('：')
}
fn headerish(g: &Grid, m: usize) -> bool {
    let c = g.cell(m);
    !kv_label(&c.text) && (c.fill || c.bold)
}
fn keyish(g: &Grid, m: usize) -> bool {
    headerish(g, m) || g.cell(m).text.trim().ends_with([':', '：'])
}
/// Nearly every cell is styled and at least half look like header labels.
fn is_header_row(g: &Grid, r: usize, c0: usize, c1: usize, first: bool) -> bool {
    let ms = g.text_masters(r, c0, c1);
    if ms.len() < if first { 2 } else { 1 } {
        return false;
    }
    let styled = ms
        .iter()
        .filter(|&&m| headerish(g, m) || g.cell(m).fill)
        .count();
    let heads = ms.iter().filter(|&&m| headerish(g, m)).count();
    styled * 5 >= ms.len() * 4 && heads * 2 >= ms.len()
}
fn is_strict_header_row(g: &Grid, r: usize, c0: usize, c1: usize) -> bool {
    let ms = g.text_masters(r, c0, c1);
    ms.len() >= 2 && ms.iter().filter(|&&m| headerish(g, m)).count() * 5 >= ms.len() * 4
}
/// The row above is a shorter key/value row (coloured key, plain value):
/// metadata above a wider table starts a new region.
fn kv_above(g: &Grid, r: usize, c0: usize, c1: usize) -> bool {
    let above = g.text_masters(r - 1, c0, c1);
    if above.len() < 2 || above.len() >= g.text_masters(r, c0, c1).len() {
        return false;
    }
    headerish(g, above[0]) && above.iter().any(|&m| !g.cell(m).fill && !g.cell(m).bold)
}
/// A vertical header merge from above (second header level) continues the header.
fn continues_header(g: &Grid, r: usize, c0: usize, c1: usize) -> bool {
    (c0..=c1).any(|c| {
        g.covering(r, c)
            .is_some_and(|m| g.masters[m].r < r && g.masters[m].text && headerish(g, m))
    })
}

// ---------- segmentation ----------

#[derive(Clone, Copy)]
struct Leaf {
    r0: usize,
    r1: usize,
    c0: usize,
    c1: usize,
}

fn spans(a: usize, b: usize, keep: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut start = None;
    for i in a..=b {
        match (keep(i), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                parts.push((s, i - 1));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        parts.push((s, b));
    }
    parts
}

/// Recursive split on empty rows/columns, bordered/unbordered boundaries and header jumps.
fn segment(g: &Grid, leaf: Leaf, out: &mut Vec<Leaf>, structural: bool) {
    let Leaf {
        mut r0,
        mut r1,
        mut c0,
        mut c1,
    } = leaf;
    if !g.used(r0, r1, c0, c1) {
        return;
    }
    while !g.used(r0, r0, c0, c1) {
        r0 += 1;
    }
    while !g.used(r1, r1, c0, c1) {
        r1 -= 1;
    }
    while !g.used(r0, r1, c0, c0) {
        c0 += 1;
    }
    while !g.used(r0, r1, c1, c1) {
        c1 -= 1;
    }
    if !g.any_text(r0, r1, c0, c1) {
        return;
    }
    // 1) Rows with neither text nor border, or two or more rows without text.
    let mut gap: Vec<bool> = (r0..=r1).map(|r| !g.used(r, r, c0, c1)).collect();
    let mut r = r0;
    while r <= r1 {
        let mut e = r;
        while e <= r1 && !g.any_text(e, e, c0, c1) {
            e += 1;
        }
        if e - r >= 2 {
            gap[r - r0..e - r0].iter_mut().for_each(|x| *x = true);
        }
        r = e.max(r + 1);
    }
    let row_parts = spans(r0, r1, |r| !gap[r - r0]);
    if row_parts.len() > 1 {
        for (a, b) in row_parts {
            segment(
                g,
                Leaf {
                    r0: a,
                    r1: b,
                    c0,
                    c1,
                },
                out,
                structural,
            );
        }
        return;
    }
    // 2) Columns with neither text nor border.
    let col_parts = spans(c0, c1, |c| g.used(r0, r1, c, c));
    if col_parts.len() > 1 {
        for (a, b) in col_parts {
            segment(
                g,
                Leaf {
                    r0,
                    r1,
                    c0: a,
                    c1: b,
                },
                out,
                structural,
            );
        }
        return;
    }
    // 3) Bordered/unbordered boundary, or a header row followed by data.
    if structural {
        let data_after = |r: usize| {
            (r + 1..=r1).any(|k| {
                !g.text_masters(k, c0, c1).is_empty() && !is_header_row(g, k, c0, c1, false)
            })
        };
        let cuts: Vec<usize> = (r0 + 1..=r1)
            .filter(|&r| {
                g.any_border(r, r, c0, c1) != g.any_border(r - 1, r - 1, c0, c1)
                    || is_header_row(g, r, c0, c1, true)
                        && !is_header_row(g, r - 1, c0, c1, false)
                        && !continues_header(g, r, c0, c1)
                        && data_after(r)
                        && (is_strict_header_row(g, r, c0, c1) || kv_above(g, r, c0, c1))
            })
            .collect();
        if !cuts.is_empty() {
            let mut a = r0;
            for cut in cuts.into_iter().chain([r1 + 1]) {
                segment(
                    g,
                    Leaf {
                        r0: a,
                        r1: cut - 1,
                        c0,
                        c1,
                    },
                    out,
                    false,
                );
                a = cut;
            }
            return;
        }
    }
    out.push(Leaf { r0, r1, c0, c1 });
}

fn trim_to_text(g: &Grid, mut l: Leaf) -> Leaf {
    while l.r0 < l.r1 && !g.any_text(l.r0, l.r0, l.c0, l.c1) {
        l.r0 += 1;
    }
    while l.r1 > l.r0 && !g.any_text(l.r1, l.r1, l.c0, l.c1) {
        l.r1 -= 1;
    }
    while l.c0 < l.c1 && !g.any_text(l.r0, l.r1, l.c0, l.c0) {
        l.c0 += 1;
    }
    while l.c1 > l.c0 && !g.any_text(l.r0, l.r1, l.c1, l.c1) {
        l.c1 -= 1;
    }
    l
}

// ---------- text ----------

struct Text {
    text: String,
    segments: usize,
    whole: bool,
}
fn tidy(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::new();
    let mut blank = String::new();
    for ch in s.chars() {
        if ch == ' ' || ch == '\t' {
            blank.push(ch);
            continue;
        }
        if ch != '\n' && !blank.is_empty() {
            out.push_str(if blank.chars().count() >= 2 {
                " "
            } else {
                &blank
            });
        }
        blank.clear();
        out.push(ch);
    }
    out.trim().to_owned()
}
/// Applies the strike mode; adjacent struck runs form one segment and
/// whitespace-only runs follow the previous segment.
fn cell_text(cell: &Cell, opts: &Options) -> Text {
    let fallback = [(cell.text.clone(), cell.strike)];
    let source = if cell.runs.is_empty() {
        &fallback[..]
    } else {
        &cell.runs[..]
    };
    let mut groups: Vec<(bool, String)> = Vec::new();
    for (text, strike) in source {
        let s = if text.trim().is_empty() {
            groups.last().is_some_and(|g| g.0)
        } else {
            *strike
        };
        match groups.last_mut() {
            Some(last) if last.0 == s => last.1.push_str(text),
            _ => groups.push((s, text.clone())),
        }
    }
    let segments = groups.iter().filter(|g| g.0).count();
    let whole = segments > 0 && groups.iter().all(|g| g.0 || g.1.trim().is_empty());
    let joined: String = groups
        .iter()
        .map(|(s, text)| match (s, opts.strike) {
            (false, _) | (true, StrikeMode::Keep) => text.clone(),
            (true, StrikeMode::Strip) => " ".into(),
            (true, StrikeMode::Mark) => {
                let lead = &text[..text.len() - text.trim_start().len()];
                let trail = &text[text.trim_end().len()..];
                format!("{lead}~~{}~~{trail}", text.trim())
            }
        })
        .collect();
    let mut text = tidy(&joined);
    if opts.include_formulas
        && let Some(f) = &cell.formula
    {
        text = format!("{text} [={f}]").trim().to_owned();
    }
    Text {
        text,
        segments,
        whole,
    }
}
struct Meta {
    raw: bool,
    whole: bool,
    segments: usize,
}
fn meta(g: &Grid, m: usize, t: &Text) -> Meta {
    Meta {
        raw: !g.cell(m).text.trim().is_empty(),
        whole: t.whole,
        segments: t.segments,
    }
}
/// Row-level deletion: at least half of the non-empty cells are wholly struck.
fn row_deleted(meta: &[Meta]) -> bool {
    let non_empty: Vec<_> = meta.iter().filter(|m| m.raw).collect();
    !non_empty.is_empty() && non_empty.iter().filter(|m| m.whole).count() * 2 >= non_empty.len()
}

// ---------- regions ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Table,
    Kv,
    Banner,
    Notes,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Kv => "kv-table",
            Self::Banner => "banner",
            Self::Notes => "notes",
        }
    }
}
struct Row {
    row: usize,
    cells: Vec<String>,
    links: Vec<Option<String>>,
    deleted: bool,
    segments: usize,
}
struct Field {
    key: String,
    value: String,
    link: Option<String>,
    row: usize,
    deleted: bool,
    segments: usize,
}
struct Line {
    text: String,
    link: Option<String>,
    row: usize,
    deleted: bool,
    segments: usize,
}
struct Region {
    kind: Kind,
    leaf: Leaf,
    bordered: bool,
    text_rows: Vec<usize>,
    header_rows: Vec<usize>,
    heading: Option<String>,
    heading_row: Option<usize>,
    id: String,
    title: String,
    headers: Vec<String>,
    logical: usize,
    rows: Vec<Row>,
    fields: Vec<Field>,
    lines: Vec<Line>,
}
impl Region {
    fn first_row(&self) -> usize {
        self.heading_row.unwrap_or(self.leaf.r0)
    }
    fn has_content(&self) -> bool {
        match self.kind {
            Kind::Kv => !self.fields.is_empty(),
            Kind::Table => self
                .rows
                .iter()
                .any(|r| r.cells.iter().any(|c| !c.is_empty())),
            _ => self.lines.iter().any(|l| !l.text.is_empty()),
        }
    }
}

fn is_numericish(s: &str) -> bool {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_digit() || ".,:/%".contains(c) || c.is_whitespace())
}
fn is_bullet(s: &str) -> bool {
    let n = s.chars().count();
    (1..=2).contains(&n) && s.chars().all(|c| "・■□●○◆◇▼▽▶►◎★☆→⇒※•＊*-－—".contains(c))
}
fn heading_mark(s: &str) -> bool {
    if s.starts_with(|c: char| "■□●○◆◇▼▽▶►◎★☆【#".contains(c)) {
        return true;
    }
    let chars: Vec<char> = s.chars().collect();
    let digits = |from: usize| {
        chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let ends = |i: usize| {
        chars
            .get(i)
            .is_some_and(|&c| ".．、)".contains(c) || c.is_whitespace())
    };
    let mut i = digits(0);
    if i == 0 {
        return false;
    }
    loop {
        if ends(i) {
            return true;
        }
        if chars.get(i) != Some(&'.') || digits(i + 1) == 0 {
            return false;
        }
        i += 1 + digits(i + 1);
    }
}

/// Unbordered regular grid: a non-numeric header of two or more cells; every
/// later cell starts on a header column; most rows have two cells; no bullets.
fn aligned_grid(g: &Grid, text_rows: &[usize], c0: usize, c1: usize) -> bool {
    if text_rows.len() < 2 {
        return false;
    }
    let rows: Vec<_> = text_rows
        .iter()
        .map(|&r| g.text_masters(r, c0, c1))
        .collect();
    let head = &rows[0];
    if head.len() < 2 || head.iter().any(|&m| is_numericish(g.cell(m).text.trim())) {
        return false;
    }
    let cols: BTreeSet<_> = head.iter().map(|&m| g.masters[m].c).collect();
    let mut multi = 0;
    for ms in &rows {
        if is_bullet(g.cell(ms[0]).text.trim())
            || ms.iter().any(|&m| !cols.contains(&g.masters[m].c))
        {
            return false;
        }
        multi += usize::from(ms.len() >= 2);
    }
    multi == rows.len() || multi >= 2 && multi * 4 >= rows.len() * 3
}

fn classify(g: &Grid, leaf: Leaf) -> Region {
    let Leaf { r0, r1, c0, c1 } = leaf;
    let text_rows: Vec<usize> = (r0..=r1)
        .filter(|&r| !g.text_masters(r, c0, c1).is_empty())
        .collect();
    let bordered = g.any_border(r0, r1, c0, c1);
    let mut header_rows = Vec::new();
    if text_rows.len() > 1 && is_header_row(g, text_rows[0], c0, c1, true) {
        header_rows.push(text_rows[0]);
        let mut i = 1;
        while i < text_rows.len() - 1
            && header_rows.len() < 3
            && is_header_row(g, text_rows[i], c0, c1, false)
        {
            header_rows.push(text_rows[i]);
            i += 1;
        }
    }
    let max_per_row = text_rows
        .iter()
        .map(|&r| g.text_masters(r, c0, c1).len())
        .max()
        .unwrap_or(0);
    let key_rows = text_rows
        .iter()
        .filter(|&&r| keyish(g, g.text_masters(r, c0, c1)[0]))
        .count();
    let kind = if !header_rows.is_empty() {
        Kind::Table
    } else if (2..=8).contains(&max_per_row) && key_rows * 5 >= text_rows.len() * 3 {
        Kind::Kv
    } else if bordered && text_rows.len() > 1 && max_per_row > 1
        || aligned_grid(g, &text_rows, c0, c1)
    {
        header_rows.push(text_rows[0]);
        Kind::Table
    } else if text_rows.len() == 1 && max_per_row <= 2 {
        Kind::Banner
    } else {
        Kind::Notes
    };
    Region {
        kind,
        leaf,
        bordered,
        text_rows,
        header_rows,
        heading: None,
        heading_row: None,
        id: String::new(),
        title: String::new(),
        headers: vec![],
        logical: 1,
        rows: vec![],
        fields: vec![],
        lines: vec![],
    }
}

fn build_table(g: &Grid, rg: &mut Region, opts: &Options) {
    let Leaf { c0, c1, r1, .. } = rg.leaf;
    let first_header = rg.header_rows[0];
    let last_header = *rg.header_rows.last().unwrap();
    let body: Vec<usize> = rg
        .text_rows
        .iter()
        .copied()
        .filter(|&r| r > last_header)
        .collect();
    // Column starts from header cells plus starts shared by most data rows,
    // so a narrow header never flattens a wider data table.
    let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
    for &r in &body {
        for m in g.text_masters(r, c0, c1) {
            *counts.entry(g.masters[m].c).or_default() += 1;
        }
    }
    let need = 2.max(body.len().div_ceil(2));
    let starts: Vec<usize> = rg
        .header_rows
        .iter()
        .flat_map(|&r| g.text_masters(r, c0, c1))
        .map(|m| g.masters[m].c)
        .chain(
            counts
                .into_iter()
                .filter(|&(_, n)| n >= need)
                .map(|(c, _)| c),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let starts = if starts.is_empty() { vec![c0] } else { starts };
    let col_of = |c: usize| starts.iter().rposition(|&s| s <= c).unwrap_or(0);
    let n = starts.len();
    rg.headers = starts
        .iter()
        .map(|&s| {
            let mut seen = BTreeSet::new();
            let mut labels: Vec<String> = Vec::new();
            for &r in &rg.header_rows {
                let Some(m) = g.covering(r, s) else { continue };
                if !seen.insert(m) || g.masters[m].r < first_header || g.masters[m].r > last_header
                {
                    continue;
                }
                let t = cell_text(g.cell(m), opts).text.replace('\n', " ");
                if !t.is_empty() && !labels.contains(&t) {
                    labels.push(t);
                }
            }
            labels.join(" / ")
        })
        .collect();
    for r in last_header + 1..=r1 {
        let anchored = g.text_masters(r, c0, c1);
        if anchored.is_empty() {
            continue;
        }
        let mut parts: Vec<Vec<String>> = vec![Vec::new(); n];
        let mut links: Vec<Option<String>> = vec![None; n];
        let mut metas = Vec::new();
        for &m in &anchored {
            let t = cell_text(g.cell(m), opts);
            metas.push(meta(g, m, &t));
            if t.text.is_empty() {
                continue;
            }
            let k = col_of(g.masters[m].c);
            parts[k].push(t.text);
            links[k] = if parts[k].len() == 1 {
                g.cell(m).link.clone()
            } else {
                None
            };
        }
        // Vertical merges (group columns) fill down so every row stays complete.
        for (k, &s) in starts.iter().enumerate() {
            if !parts[k].is_empty() {
                continue;
            }
            if let Some(m) = g.covering(r, s) {
                let master = &g.masters[m];
                if master.r < r && master.r > last_header && master.text {
                    let t = cell_text(g.cell(m), opts);
                    if !t.text.is_empty() {
                        parts[k].push(t.text);
                    }
                }
            }
        }
        rg.rows.push(Row {
            row: r,
            cells: parts.into_iter().map(|p| p.join(" ")).collect(),
            links,
            deleted: row_deleted(&metas),
            segments: metas.iter().map(|m| m.segments).sum(),
        });
    }
    rg.logical = n;
}

fn build_kv(g: &Grid, rg: &mut Region, opts: &Options) {
    let Leaf { c0, c1, .. } = rg.leaf;
    let any_key = rg.text_rows.iter().any(|&r| {
        g.text_masters(r, c0, c1)
            .into_iter()
            .any(|m| headerish(g, m))
    });
    let mut max_cols = 0;
    for &r in &rg.text_rows {
        let ms = g.text_masters(r, c0, c1);
        max_cols = max_cols.max(ms.len());
        let texts: Vec<(usize, Text)> = ms
            .iter()
            .map(|&m| (m, cell_text(g.cell(m), opts)))
            .collect();
        // Pairs of (optional key, values).
        let mut pairs: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
        for (i, (m, _)) in texts.iter().enumerate() {
            let is_key = if any_key { keyish(g, *m) } else { i % 2 == 0 };
            if is_key || pairs.is_empty() {
                pairs.push(if is_key {
                    (Some(i), vec![])
                } else {
                    (None, vec![i])
                });
            } else {
                pairs.last_mut().unwrap().1.push(i);
            }
        }
        for (key, values) in pairs {
            let items: Vec<usize> = key.into_iter().chain(values.iter().copied()).collect();
            let metas: Vec<Meta> = items
                .iter()
                .map(|&i| meta(g, texts[i].0, &texts[i].1))
                .collect();
            let deleted = metas.iter().any(|q| q.raw && q.whole)
                && (key.is_some_and(|k| texts[k].1.whole)
                    || values.iter().all(|&v| texts[v].1.whole));
            rg.fields.push(Field {
                key: key.map_or_else(String::new, |k| {
                    let t = &texts[k].1.text;
                    t.trim_end()
                        .strip_suffix([':', '：'])
                        .unwrap_or(t)
                        .to_owned()
                }),
                value: values
                    .iter()
                    .map(|&v| texts[v].1.text.as_str())
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                link: if values.len() == 1 {
                    g.cell(texts[values[0]].0).link.clone()
                } else {
                    None
                },
                row: r,
                deleted,
                segments: metas.iter().map(|m| m.segments).sum(),
            });
        }
        let metas: Vec<Meta> = texts.iter().map(|(m, t)| meta(g, *m, t)).collect();
        rg.rows.push(Row {
            row: r,
            cells: texts.iter().map(|(_, t)| t.text.clone()).collect(),
            links: vec![],
            deleted: row_deleted(&metas),
            segments: metas.iter().map(|m| m.segments).sum(),
        });
    }
    rg.logical = max_cols;
}

fn build_lines(g: &Grid, rg: &mut Region, opts: &Options) {
    let Leaf { c0, c1, .. } = rg.leaf;
    for &r in &rg.text_rows {
        let ms = g.text_masters(r, c0, c1);
        let texts: Vec<Text> = ms.iter().map(|&m| cell_text(g.cell(m), opts)).collect();
        let metas: Vec<Meta> = ms.iter().zip(&texts).map(|(&m, t)| meta(g, m, t)).collect();
        rg.lines.push(Line {
            text: texts
                .iter()
                .map(|t| t.text.as_str())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join("  "),
            link: if ms.len() == 1 {
                g.cell(ms[0]).link.clone()
            } else {
                None
            },
            row: r,
            deleted: row_deleted(&metas),
            segments: metas.iter().map(|m| m.segments).sum(),
        });
    }
}

struct SheetResult {
    name: String,
    index: usize,
    raw_rows: usize,
    raw_cols: usize,
    regions: Vec<Region>,
    callouts: Vec<(Callout, Option<String>, String)>,
    omitted_rows: usize,
    omitted_callouts: usize,
    found: usize,
    stripped: usize,
}
impl SheetResult {
    fn compressed(&self) -> usize {
        self.regions
            .iter()
            .filter(|r| matches!(r.kind, Kind::Table | Kind::Kv))
            .map(|r| r.logical)
            .max()
            .unwrap_or(0)
    }
}

fn analyze(ctx: &Context<'_>, name: &str, index: usize) -> Result<SheetResult> {
    let sheet = ctx
        .book
        .sheet_part(name)
        .ok_or_else(|| invalid(format!("sheet not found: {name}")))?;
    let merged: Vec<_> = sheet
        .merged
        .iter()
        .map(|&(l, t, r, b)| {
            (
                t as usize - 1,
                l as usize - 1,
                b as usize - 1,
                r as usize - 1,
            )
        })
        .collect();
    let root = sheet.doc.root().map_err(invalid)?;
    let parsed = parse_sheet(ctx, name, root, &merged);
    let g = Grid::new(parsed.cells, &merged)?;
    let opts = ctx.opts;
    let mut leaves = Vec::new();
    if g.rows() > 0 && g.cols > 0 {
        segment(
            &g,
            Leaf {
                r0: 0,
                r1: g.rows() - 1,
                c0: 0,
                c1: g.cols - 1,
            },
            &mut leaves,
            true,
        );
    }
    leaves.sort_by_key(|l| (l.r0, l.c0));
    let mut regions: Vec<Region> = leaves
        .into_iter()
        .map(|l| classify(&g, trim_to_text(&g, l)))
        .collect();

    // A single unbordered line right above (or one row apart, with a heading
    // mark) a table or key/value block becomes that block's title.
    let mut consumed = BTreeSet::new();
    for i in 0..regions.len() {
        let l = &regions[i];
        let ms = g.text_masters(l.text_rows[0], l.leaf.c0, l.leaf.c1);
        if l.bordered || l.text_rows.len() != 1 || ms.len() != 1 {
            continue;
        }
        let text = g.cell(ms[0]).text.trim().to_owned();
        let (lr0, lr1, lc0, lc1) = (l.leaf.r0, l.leaf.r1, l.leaf.c0, l.leaf.c1);
        let Some(next) = (i + 1..regions.len()).find(|&j| {
            regions[j].leaf.r0 > lr1 && regions[j].leaf.c1 >= lc0 && regions[j].leaf.c0 <= lc1
        }) else {
            continue;
        };
        let n = &mut regions[next];
        if !matches!(n.kind, Kind::Table | Kind::Kv) || n.heading.is_some() {
            continue;
        }
        let dist = n.leaf.r0 - lr1;
        if dist == 1 || dist <= 2 && heading_mark(&text) {
            let stripped = text
                .strip_prefix(|c: char| "■□●◆◇▼▽▶►◎★☆".contains(c))
                .unwrap_or(&text);
            n.heading = Some(stripped.trim().to_owned());
            n.heading_row = Some(lr0);
            consumed.insert(i);
        }
    }
    let mut i = 0;
    regions.retain(|_| {
        i += 1;
        !consumed.contains(&(i - 1))
    });
    for (i, rg) in regions.iter_mut().enumerate() {
        if rg.kind == Kind::Banner
            && i > 0
            && !g
                .text_masters(rg.text_rows[0], rg.leaf.c0, rg.leaf.c1)
                .iter()
                .any(|&m| g.cell(m).bold)
        {
            rg.kind = Kind::Notes;
        }
    }
    let mut counters: HashMap<&str, usize> = HashMap::new();
    for (idx, rg) in regions.iter_mut().enumerate() {
        let counter = counters.entry(rg.kind.name()).or_default();
        *counter += 1;
        rg.id = format!("{index}:r{idx}");
        match rg.kind {
            Kind::Table => {
                build_table(&g, rg, opts);
                rg.title = rg
                    .heading
                    .clone()
                    .unwrap_or_else(|| format!("Table {counter}"));
            }
            Kind::Kv => {
                build_kv(&g, rg, opts);
                rg.title = rg
                    .heading
                    .clone()
                    .unwrap_or_else(|| format!("Info {counter}"));
            }
            Kind::Banner | Kind::Notes => {
                build_lines(&g, rg, opts);
                rg.title = if rg.kind == Kind::Banner {
                    rg.lines
                        .iter()
                        .map(|l| l.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    rg.heading
                        .clone()
                        .unwrap_or_else(|| format!("Notes {counter}"))
                };
            }
        }
    }

    // Callouts: drop those anchored on skipped hidden rows, then attach each
    // to the region it falls in for a short "near" context.
    let mut omitted_callouts = 0;
    let mut callouts = Vec::new();
    if opts.include_callouts {
        for co in drawings::sheet_callouts(ctx.book, sheet.part, index)? {
            if parsed.hidden_rows.contains(&co.anchor_row) {
                omitted_callouts += 1;
                continue;
            }
            let row = co.anchor_row as usize - 1;
            let inside = |rg: &&Region| row >= rg.first_row() && row <= rg.leaf.r1;
            let host = regions
                .iter()
                .filter(|rg| rg.kind == Kind::Table)
                .find(inside)
                .or_else(|| regions.iter().find(inside))
                .or_else(|| regions.iter().rev().find(|rg| rg.first_row() <= row));
            let near = host
                .and_then(|h| {
                    if h.rows.is_empty() {
                        h.lines
                            .iter()
                            .rev()
                            .find(|l| l.row <= row)
                            .map(|l| l.text.clone())
                    } else {
                        h.rows.iter().rev().find(|x| x.row <= row).map(|x| {
                            x.cells
                                .iter()
                                .filter(|c| !c.is_empty())
                                .take(2)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    }
                })
                .map(|t| t.chars().take(60).collect())
                .unwrap_or_default();
            callouts.push((co, host.map(|h| h.id.clone()), near));
        }
    }

    // Strike statistics, then drop wholly struck entries in strip mode.
    let strip = opts.strike == StrikeMode::Strip;
    let (mut found, mut stripped) = (0, 0);
    let mut count = |deleted: bool, segments: usize| {
        let n = if deleted { 1 } else { segments };
        found += n;
        if strip {
            stripped += n;
        }
    };
    for rg in &mut regions {
        match rg.kind {
            Kind::Kv => rg.fields.iter().for_each(|f| count(f.deleted, f.segments)),
            Kind::Table => rg.rows.iter().for_each(|r| count(r.deleted, r.segments)),
            _ => rg.lines.iter().for_each(|l| count(l.deleted, l.segments)),
        }
        if strip {
            rg.rows.retain(|r| !r.deleted);
            rg.fields.retain(|f| !f.deleted);
            rg.lines.retain(|l| !l.deleted);
        }
    }
    Ok(SheetResult {
        name: name.to_owned(),
        index,
        raw_rows: parsed.raw_rows,
        raw_cols: parsed.raw_cols,
        regions,
        callouts,
        omitted_rows: parsed.hidden_rows.len(),
        omitted_callouts,
        found,
        stripped,
    })
}

// ---------- output ----------

fn range(rg: &Region) -> String {
    format!(
        "{}{}:{}{}",
        column_name(rg.leaf.c0 as u32 + 1),
        rg.first_row() + 1,
        column_name(rg.leaf.c1 as u32 + 1),
        rg.leaf.r1 + 1
    )
}
/// Newlines (with surrounding blank lines) become one " / " separator.
fn one_line(s: &str) -> String {
    s.split('\n')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}
fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', "<br>")
}
/// External links render as `[text](url)`; URL characters that would break
/// Markdown are percent-encoded.
fn md_link(text: &str, url: Option<&str>) -> String {
    let Some(url) = url.filter(|_| !text.is_empty()) else {
        return text.to_owned();
    };
    let label = text.replace('[', "\\[").replace(']', "\\]");
    let mut target = String::new();
    for c in url.chars() {
        if c.is_whitespace() || "()|<>".contains(c) {
            let mut buf = [0; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                target.push_str(&format!("%{b:02X}"));
            }
        } else {
            target.push(c);
        }
    }
    format!("[{label}]({target})")
}
fn md_region(rg: &Region) -> String {
    match rg.kind {
        Kind::Table => {
            let mut out = format!(
                "### {}\n| {} |\n|{}|\n",
                rg.title,
                rg.headers
                    .iter()
                    .map(|h| md_cell(h))
                    .collect::<Vec<_>>()
                    .join(" | "),
                vec!["---"; rg.headers.len()].join("|")
            );
            for row in rg
                .rows
                .iter()
                .filter(|r| r.cells.iter().any(|c| !c.is_empty()))
            {
                let cells: Vec<String> = row
                    .cells
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        md_link(&md_cell(c), row.links.get(i).cloned().flatten().as_deref())
                    })
                    .collect();
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out
        }
        Kind::Kv => {
            let mut out = format!("### {}\n", rg.title);
            for f in &rg.fields {
                let key = if f.key.is_empty() {
                    String::new()
                } else {
                    format!("**{}**: ", one_line(&f.key))
                };
                out.push_str(&format!(
                    "- {key}{}\n",
                    md_link(&one_line(&f.value), f.link.as_deref())
                ));
            }
            out
        }
        Kind::Banner | Kind::Notes => {
            let lines: Vec<String> = rg
                .lines
                .iter()
                .filter(|l| !l.text.is_empty())
                .map(|l| md_link(&l.text.replace('\n', "  \n"), l.link.as_deref()))
                .collect();
            if rg.kind == Kind::Banner {
                return format!("**{}**\n", lines.join(" / "));
            }
            let mut out = if rg.title.starts_with("Notes") {
                String::new()
            } else {
                format!("### {}\n", rg.title)
            };
            for l in lines {
                out.push_str(&format!("- {l}\n"));
            }
            out
        }
    }
}
fn md_callouts(callouts: &[(Callout, Option<String>, String)]) -> String {
    let mut out = String::from("### Callouts\n");
    for (co, _, near) in callouts {
        let label = if near.is_empty() {
            co.anchor_ref.clone()
        } else {
            format!("{} → {}", co.anchor_ref, one_line(near))
        };
        out.push_str(&format!("- [{label}] {}\n", one_line(&co.text)));
    }
    out
}
fn json_region(rg: &Region) -> Value {
    let mut v = json!({"id":rg.id,"kind":rg.kind.name(),"title":rg.title,"range":range(rg)});
    match rg.kind {
        Kind::Table => {
            v["headerRowCount"] = json!(rg.header_rows.len());
            v["columns"] = json!(rg.headers);
            v["rows"] = rg
                .rows
                .iter()
                .filter(|r| r.cells.iter().any(|c| !c.is_empty()))
                .map(|r| {
                    let mut row = json!({"row":r.row + 1,"cells":r.cells});
                    if r.links.iter().any(Option::is_some) {
                        row["links"] = json!(r.links);
                    }
                    row
                })
                .collect();
        }
        Kind::Kv => {
            v["fields"] = rg
                .fields
                .iter()
                .map(|f| {
                    let mut field = json!({"row":f.row + 1,"key":f.key,"value":f.value});
                    if let Some(link) = &f.link {
                        field["link"] = json!(link);
                    }
                    field
                })
                .collect();
        }
        Kind::Banner | Kind::Notes => {
            v["lines"] = rg
                .lines
                .iter()
                .filter(|l| !l.text.is_empty())
                .map(|l| {
                    let mut line = json!({"row":l.row + 1,"text":l.text});
                    if let Some(link) = &l.link {
                        line["link"] = json!(link);
                    }
                    line
                })
                .collect();
        }
    }
    v
}
fn json_callout((co, host, near): &(Callout, Option<String>, String)) -> Value {
    json!({"id":co.id,"anchorRef":co.anchor_ref,"anchorRow":co.anchor_row,"anchorCol":co.anchor_col,
        "shapeType":co.shape_type,"text":co.text,"nearRegionId":host,"nearText":near})
}

/// Workbook sheets in document order as `(name, hidden)`.
fn workbook_sheets(book: &Book) -> Result<(Vec<(String, bool)>, bool)> {
    let root = book.workbook_doc().root().map_err(invalid)?;
    let date1904 = kid(root, "workbookPr")
        .and_then(|p| p.attrs.get("date1904"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let sheets = kid(root, "sheets")
        .map(|s| {
            s.elements()
                .filter(|e| e.local_name() == "sheet")
                .filter_map(|e| {
                    let state = e.attrs.get("state").map(|s| s.to_ascii_lowercase());
                    Some((
                        e.attrs.get("name")?.clone(),
                        matches!(state.as_deref(), Some("hidden" | "veryhidden")),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((sheets, date1904))
}

fn analyze_book(book: &Book, opts: &Options) -> Result<(Vec<SheetResult>, usize)> {
    let (sheets, date1904) = workbook_sheets(book)?;
    for wanted in &opts.sheets {
        if !sheets.iter().any(|(name, _)| name == wanted) {
            return Err(invalid(format!("sheet not found: {wanted}")));
        }
    }
    let ctx = Context {
        book,
        xfs: parse_styles(book)?,
        date1904,
        opts,
    };
    let mut hidden_sheets = 0;
    let mut results = Vec::new();
    for (index, (name, hidden)) in sheets.iter().enumerate() {
        if !opts.sheets.is_empty() && !opts.sheets.contains(name) {
            continue;
        }
        if *hidden && !opts.include_hidden {
            hidden_sheets += 1;
            continue;
        }
        results.push(analyze(&ctx, name, index)?);
    }
    Ok((results, hidden_sheets))
}

fn md_sheet(s: &SheetResult) -> String {
    let mut out = format!("\n## {}\n", s.name);
    for rg in s.regions.iter().filter(|r| r.has_content()) {
        out.push_str(&md_region(rg));
        out.push('\n');
    }
    if !s.callouts.is_empty() {
        out.push_str(&md_callouts(&s.callouts));
        out.push('\n');
    }
    out
}

fn json_sheet(s: &SheetResult) -> Value {
    json!({
        "name": s.name,
        "index": s.index,
        "rawRows": s.raw_rows,
        "rawCols": s.raw_cols,
        "compressedColsMax": s.compressed(),
        "omittedRows": s.omitted_rows,
        "omittedCallouts": s.omitted_callouts,
        "regions": s.regions.iter().filter(|r| r.has_content()).map(json_region).collect::<Vec<_>>(),
        "callouts": s.callouts.iter().map(json_callout).collect::<Vec<_>>(),
    })
}

fn skipped_note(
    hidden_sheets: usize,
    hidden_rows: usize,
    hidden_callouts: usize,
) -> Option<String> {
    let skipped: Vec<String> = [
        (hidden_sheets, "hidden sheet(s)"),
        (hidden_rows, "hidden row(s)"),
        (hidden_callouts, "callout(s) on hidden rows"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    (!skipped.is_empty()).then(|| {
        format!(
            "> Note: skipped {}; pass --include-hidden to include.\n",
            skipped.join(", ")
        )
    })
}

pub(crate) fn read(book: &Book, file_name: &str, opts: &Options) -> Result<Value> {
    let (results, hidden_sheets) = analyze_book(book, opts)?;
    let hidden_rows: usize = results.iter().map(|s| s.omitted_rows).sum();
    let hidden_callouts: usize = results.iter().map(|s| s.omitted_callouts).sum();
    let stats = json!({
        "sheetsProcessed": results.len(),
        "rawGridColsMax": results.iter().map(|s| s.raw_cols).max().unwrap_or(0),
        "compressedColsMax": results.iter().map(SheetResult::compressed).max().unwrap_or(0),
        "regionsDetected": results.iter().map(|s| s.regions.len()).sum::<usize>(),
        "calloutsRecovered": results.iter().map(|s| s.callouts.len()).sum::<usize>(),
        "strikethroughsFound": results.iter().map(|s| s.found).sum::<usize>(),
        "strikethroughsStripped": results.iter().map(|s| s.stripped).sum::<usize>(),
    });
    let mut report = json!({
        "format": if opts.format == Format::Markdown { "markdown" } else { "json" },
        "strikeMode": match opts.strike { StrikeMode::Strip => "strip", StrikeMode::Mark => "mark", StrikeMode::Keep => "keep" },
        "omitted": {"hiddenSheets": hidden_sheets, "hiddenRows": hidden_rows, "hiddenCallouts": hidden_callouts},
        "stats": stats,
    });
    if opts.format == Format::Json {
        report["sheets"] = results.iter().map(json_sheet).collect();
        return Ok(report);
    }
    let mut md = format!("# {file_name}\n");
    if let Some(note) = skipped_note(hidden_sheets, hidden_rows, hidden_callouts) {
        md.push_str(&note);
    }
    for s in &results {
        md.push_str(&md_sheet(s));
    }
    report["markdown"] = json!(md);
    report["sheetSummaries"] = results
        .iter()
        .map(|s| {
            json!({"name":s.name,"index":s.index,"rawRows":s.raw_rows,"rawCols":s.raw_cols,
                "compressedColsMax":s.compressed(),"regionCount":s.regions.len(),"calloutCount":s.callouts.len(),
                "omittedRows":s.omitted_rows,"omittedCallouts":s.omitted_callouts})
        })
        .collect();
    Ok(report)
}

pub(crate) fn summarize(book: &Book, file_name: &str, opts: &Options) -> Result<Value> {
    let (results, hidden_sheets) = analyze_book(book, opts)?;
    if opts.format == Format::Json {
        let items: Vec<Value> = results
            .iter()
            .map(|s| {
                let est = serde_json::to_vec(&json_sheet(s))
                    .map(|v| v.len())
                    .unwrap_or(0);
                json!({
                    "name": s.name,
                    "index": s.index,
                    "rawRows": s.raw_rows,
                    "rawCols": s.raw_cols,
                    "compressedColsMax": s.compressed(),
                    "regionCount": s.regions.len(),
                    "calloutCount": s.callouts.len(),
                    "omittedRows": s.omitted_rows,
                    "omittedCallouts": s.omitted_callouts,
                    "estimatedBytes": est,
                })
            })
            .collect();
        return Ok(Value::Array(items));
    }
    let hidden_rows: usize = results.iter().map(|s| s.omitted_rows).sum();
    let hidden_callouts: usize = results.iter().map(|s| s.omitted_callouts).sum();
    let mut out = format!("# {file_name} (summary)\n");
    if let Some(note) = skipped_note(hidden_sheets, hidden_rows, hidden_callouts) {
        out.push_str(&note);
    }
    out.push_str("\n| Sheet | Rows | Raw Cols | Compressed Cols | Regions | Callouts | Omitted (Rows/Callouts) | Est. Bytes |\n");
    out.push_str("| --- | ---: | ---: | ---: | ---: | ---: | --- | ---: |\n");
    for s in &results {
        let est = md_sheet(s).len();
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} / {} | {} |\n",
            md_cell(&s.name),
            s.raw_rows,
            s.raw_cols,
            s.compressed(),
            s.regions.len(),
            s.callouts.len(),
            s.omitted_rows,
            s.omitted_callouts,
            est
        ));
    }
    Ok(Value::String(out))
}
