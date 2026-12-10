# hogan-xlsx

Read-only grid-paper (方眼紙 / Excel specification) `.xlsx` layout compression to Markdown and structured JSON, plus an Agent Skill (`hogan-xlsx-md`).

**日本語:** Excel の「方眼紙」仕様書（細かい列幅・セル結合・罫線ブロック・吹き出し注記を含む `.xlsx`）を読み取り専用で解析し、空白列の羅列を省いた Markdown テーブル・Key/Value ブロック・図形/コメント一覧へ圧縮し、Markdown または構造化 JSON として出力する単一 Rust バイナリおよび Agent Skill です（`.xls` 非対応）。

**中文：** 只读解析 Excel「方眼紙」（方眼纸）设计文档（含大量窄列、合并单元格、边框区块、浮动图形与批注的 `.xlsx`），压缩多余空列并还原为逻辑表格、键值对区块、说明与图形/批注列表，输出纯 Markdown 或结构化 JSON，并附带 Agent Skill（不支持旧版 `.xls`）。

## Why hogan-xlsx? (Before / After)

Converters that read only cell values keep every narrow grid column, so a merged row comes out as mostly empty cells (illustrative):

```markdown
| 項目 | | | | | | | | 内容 | | | | | | | | | | | | 備考 | | | | | | | |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 認証方式 | | | | | | | | OAuth 2.0 PKCE | | | | | | | | | | | | | | | | | | | |
```

`hogan-xlsx` segments bordered/unbordered blocks, separates key/value metadata from data tables, strips struck-through revisions by default, attaches floating shapes/comments to the nearest region, and outputs compact Markdown:

```markdown
### Table 1
| 項目 | 内容 | 備考 |
|---|---|---|
| 認証方式 | OAuth 2.0 PKCE | |
```

## Comparison

As of December 2026, from each project's README and source:

| | `hogan-xlsx` | [MarkItDown](https://github.com/microsoft/markitdown) | [excel2md](https://github.com/elvezjp/excel2md) |
| --- | --- | --- | --- |
| Runtime | Single Rust binary | Python | Python 3.10+ |
| How a sheet becomes Markdown | Merges and borders rebuilt into logical tables, key/value blocks and notes | Each sheet read with pandas into one table, then rendered | Print areas detected as tables; CSV-style Markdown of whole sheets |
| Struck-through text | `strip` / `mark` / `keep` | Read as ordinary cell values | Not described |
| Floating shapes and comments | Text extracted, anchored to a cell and nearest region | Not extracted | Shapes turned into Mermaid flowcharts (opt-in); comments not described |
| Images | Not extracted | Optional, through an image callback | Extracted as files with Markdown links |
| Legacy `.xls` | No | Yes (`xlrd`) | No (`.xlsx`/`.xlsm`) |

## Install

Install the CLI binary:

```sh
cargo install --locked --git https://github.com/jieyuexing/hogan-xlsx-md-skill --tag v0.1.1
```

Install the Agent Skill:

```sh
npx skills add jieyuexing/hogan-xlsx-md-skill
```

Or copy `skills/hogan-xlsx-md/` into your agent's skill directory. See [AGENTS.md](AGENTS.md) for agent setup details.

## CLI Usage

```sh
hogan-xlsx <SOURCE> [OPTIONS]
```

Default output writes pure Markdown directly to stdout.

Options:

- `--sheet <NAME>`: Restrict to specific sheet(s) (repeatable, up to 64).
- `--format markdown|json`: Output pure Markdown (`markdown`, default) or structured JSON (`json`).
- `--strike strip|mark|keep`: How to handle struck-through text and wholly struck rows (`strip` default, `mark` as `~~text~~`, `keep` unchanged).
- `--include-hidden`: Include hidden/`veryHidden` sheets, hidden rows, and callouts anchored on hidden rows.
- `--no-callouts`: Skip floating shapes and comments.
- `--formulas`: Append stored cell formulas as `[=formula]`.
- `--max-bytes <N>`: Cap stdout at `N` bytes (default `262144` / 256 KiB; `0` for unlimited). When truncated, Markdown appends a `> Truncated: ...` line, JSON sets `truncated` and `outputTruncated` to `true` (keeping full `stats`), stderr prints a one-line warning, and exit code remains `0`.
- `--summary`: Print per-sheet `name`, `rawRows`, `rawCols`, `compressedColsMax`, region/callout counts, omitted row/callout counts, and estimated output bytes without sheet bodies (a Markdown table with `Est. Bytes`, which also notes skipped hidden sheets; or a JSON array with `--format json`).
- `--version`: Print version and exit.

Exit codes:

- `0`: Success.
- `1`: File, ZIP, or workbook parse error (one-line human-readable error on stderr).
- `2`: Invalid CLI arguments (clap error on stderr).

Legacy `.xls` files (non-ZIP / OLE2) fail immediately with exit `1` and instruct the user: `not an .xlsx (OOXML) file; legacy .xls is not supported, save it as .xlsx in Excel`.

## Output Fields & Self-Check (`--format json`)

`--format json` writes one JSON object with:

- `format`, `strikeMode`, `sourceSha256`
- `omitted`: `{ "hiddenSheets", "hiddenRows", "hiddenCallouts" }`
- `stats`: `{ "sheetsProcessed", "rawGridColsMax", "compressedColsMax", "regionsDetected", "calloutsRecovered", "strikethroughsFound", "strikethroughsStripped" }`
- `sheets`: array of sheet results, each with `name`, `index`, `rawRows`, `rawCols`, `compressedColsMax`, `omittedRows`, `omittedCallouts`, `regions`, and `callouts`.

Use `rawCols` and `compressedColsMax` per sheet to verify whether grid-paper compression helped:

- `rawCols >= 2 * compressedColsMax` (e.g. `30 -> 4`): genuine grid-paper layout compressed into logical columns.
- `rawCols ~= compressedColsMax`: already a normal uniform table; a general spreadsheet tool is better if you need filtering, counting, or exact cell coordinates.
- `compressedColsMax == 0`: no table region detected (notes, banner, or empty template).

### Reading large workbooks safely

1. Run `hogan-xlsx <file.xlsx> --summary` first on unfamiliar or large workbooks, then narrow to the target sheets with `--sheet NAME`.
2. When `> Truncated:` or `truncated: true` appears, never treat the truncated slice as complete.
3. Avoid piping `--max-bytes 0` directly into an LLM context window; redirect to a file (`hogan-xlsx <file.xlsx> --max-bytes 0 > out.md`) and read it in bounded slices.

## Library Usage

```rust
use hogan_xlsx::{Format, Options, read_path};
use std::path::Path;

let report = read_path(
    Path::new("spec.xlsx"),
    &Options {
        format: Format::Json,
        ..Options::default()
    },
)?;
```

Add `default-features = false` in `Cargo.toml` to depend only on the library without `clap`.

## Synthetic Benchmark

Measured on the in-repository synthetic 80-row x 30-column merged grid-paper fixture (`examples/synthetic_bench.rs`):

```sh
cargo run --release --example synthetic_bench
```

Observed output on Apple Silicon:

```text
synthetic_80x30: zip_bytes=4710 rawCols=30 compressedColsMax=4 md_bytes=3774 avg_ms=0.90
```

## Limitations

- **Heuristic**: Layout segmentation relies on stored text, borders, non-white fills (excluding warm yellow/red highlight fills), bold/strike, and merges; it does not render cells or interpret arbitrary color semantics.
- **Read-only**: Never edits or writes back to `.xlsx` files.
- **OOXML `.xlsx` only**: Does not extract embedded images, emit Mermaid diagrams, evaluate formulas, or read legacy binary `.xls` files.

## License

MIT — Copyright (c) 2026 jieyuexing. See [LICENSE](LICENSE).
