---
name: hogan-xlsx-md
description: Read-only grid-paper (方眼紙) XLSX design-document reader. Rebuilds merged grid layouts, bordered blocks, key/value metadata, floating shapes and comments into compact Markdown or structured JSON for specification documents (仕様書, 設計書, 画面/帳票/テーブル定義書).
metadata:
  version: 0.1.1
---

# hogan-xlsx-md — Grid-paper design documents

`hogan-xlsx <path-to.xlsx>` rebuilds 方眼紙 (grid-paper) `.xlsx` layouts into logical tables, key/value blocks, notes, floating shapes and comments.

By default it writes pure Markdown to stdout. Pass `--format json` for structured JSON (`sheets` with `regions`, `callouts`, `rawCols`, `compressedColsMax`, plus `omitted`, `stats`, and `sourceSha256`). Exit code `0` means success; `1` means a file, archive, or workbook error on stderr; `2` means invalid CLI arguments on stderr. It is lossy and read-only, so treat it as a reading view only.

If `hogan-xlsx` is not on `PATH` (for example, `hogan-xlsx --version` fails), do not run `cargo install` yourself. Tell the user to install it with:

```sh
cargo install --locked --git https://github.com/jieyuexing/hogan-xlsx-md-skill --tag v0.1.1
```

## When to use

Use `hogan-xlsx` when both hold:

- The goal is understanding the content: summarize, answer questions, review, extract requirements, or generate code/DDL/tests from a saved `.xlsx` file.
- The sheet is a document drawn on a spreadsheet grid rather than a uniform data list: many narrow uniform columns with merges, bordered blocks, `label:` or `項目：値` pairs, floating shapes or callouts, comments, struck-through revisions, or highlighted revision rows. Typical sheets are 画面定義書, 帳票定義書, 処理フロー, 機能仕様書, cover sheets and 改訂履歴 laid out on a grid; a テーブル定義書 drawn as an ordinary table reads cleanly either way.

## When not to use

Use a general spreadsheet tool instead for:

- Data lists: one header row followed by uniform records (bug lists, ledgers, exports, config lists, schedules), especially when filtering, counting, or performing exact arithmetic.
- Tasks that require exact cell coordinates, formulas for editing, stored styles, or modifying/saving a workbook.
- CSV/TSV or legacy binary `.xls` files. `hogan-xlsx` rejects `.xls` with `not an .xlsx (OOXML) file; legacy .xls is not supported, save it as .xlsx in Excel` (exit `1`). Ask the user for a copy saved as `.xlsx` from Excel; a third-party conversion can differ from the original (e.g. `#REF!` cells or shifted regions), so note that caveat when reading one.

## Self-check per sheet

When it is unclear whether a sheet is grid paper or an ordinary table, run once with `--format json` and inspect `rawCols` and `compressedColsMax` on each item in `sheets`:

- `rawCols` at least about twice `compressedColsMax` (for example `30 -> 4` or `28 -> 3` in the bundled synthetic fixtures) confirms grid-paper columns were collapsed into logical columns; keep the `hogan-xlsx` reading view.
- When `rawCols` and `compressedColsMax` are nearly equal (for example `9 -> 9` or `26 -> 26` on a uniform table), the sheet is already an ordinary table; use a general spreadsheet tool if you need filtering, counting, or exact values.
- `compressedColsMax: 0` means no table region was detected (freeform notes, a text diagram, or an empty template), and a callout alone does not make a sheet grid paper.

Limit large workbooks to the relevant sheets with repeated `--sheet NAME`.

## Flags and evidence rules

- `--strike strip` (default) drops struck text and wholly struck rows; `--strike mark` renders `~~text~~`; `--strike keep` keeps struck text plain. Use `--strike mark` when revisions or deleted requirements matter.
- Hidden sheets, hidden rows, and callouts anchored on hidden rows are skipped by default and counted in `omitted`. Pass `--include-hidden` only when the user asks for hidden content.
- `--no-callouts` skips floating shapes and comments.
- `--formulas` appends stored formulas as `[=formula]`.
- `--max-bytes N` caps stdout at `N` bytes (default `262144` / 256 KiB; `0` disables the cap).
- `--summary` prints per-sheet dimensions, counts, and estimated output bytes without emitting sheet bodies.
- Report region IDs (e.g. `0:r2`) or callout anchors (e.g. `B4`) as evidence, and mark layout reconstruction as heuristic.

## Safe reading workflow for large workbooks

1. On an unfamiliar or large workbook, run `hogan-xlsx <path-to.xlsx> --summary` first to inspect sheet names, `Raw Cols`/`Compressed Cols` and `Est. Bytes` (`rawCols`/`compressedColsMax`/`estimatedBytes` with `--format json`), then read only the relevant sheets with `--sheet NAME`.
2. If you see a `> Truncated: output stopped at ...` line in Markdown or `truncated: true` / `outputTruncated: true` in JSON, do not draw complete conclusions from the partial output. JSON truncation keeps whole regions only, so a single region larger than the cap leaves none; read that sheet as Markdown or redirect a larger `--max-bytes` to a file.
3. Never read `--max-bytes 0` output directly into agent context; if you need the full text, redirect it to a file (`hogan-xlsx <path-to.xlsx> --max-bytes 0 > out.md`) and read bounded slices from disk.
