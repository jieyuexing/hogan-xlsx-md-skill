# AGENTS.md - using and installing hogan-xlsx

Guidance for coding agents that install or use this repository. Humans: see [README.md](README.md).

`hogan-xlsx` is a read-only CLI tool and Rust library that compresses 方眼紙 (grid-paper) `.xlsx` specification workbooks into clean Markdown or structured JSON, without emitting hundreds of empty grid columns.

## Install

Install the Skill for supported agents:

```sh
npx skills add jieyuexing/hogan-xlsx-md-skill
```

Or copy `skills/hogan-xlsx-md/` into the skill directory your agent reads:

- Claude Code: `.claude/skills/hogan-xlsx-md/` or `~/.claude/skills/hogan-xlsx-md/`
- Codex: `.agents/skills/hogan-xlsx-md/` in the project

Read [skills/hogan-xlsx-md/SKILL.md](skills/hogan-xlsx-md/SKILL.md); it is the agent entry point.

Install the CLI binary (`hogan-xlsx`):

```sh
cargo install --locked --git https://github.com/jieyuexing/hogan-xlsx-md-skill --tag v0.1.1
```

Do not run `cargo install` on your own if `hogan-xlsx` is missing; tell the user the install command and wait for them to install it or grant consent.

## Use

1. On large or unfamiliar workbooks, start with `--summary`: `hogan-xlsx path/to/spec.xlsx --summary`
2. Read a grid-paper workbook as Markdown (default, capped at `--max-bytes 262144`): `hogan-xlsx path/to/spec.xlsx`
3. Inspect structured output or check compression ratios (`rawCols` vs `compressedColsMax`): `hogan-xlsx path/to/spec.xlsx --format json`
4. Keep struck-through revision text visible: `hogan-xlsx path/to/spec.xlsx --strike mark`
5. Restrict to specific sheets: `hogan-xlsx path/to/spec.xlsx --sheet SheetA --sheet SheetB`
6. Include hidden sheets/rows only when requested: `hogan-xlsx path/to/spec.xlsx --include-hidden`
7. Never read `--max-bytes 0` directly into context; redirect to a file first (`> out.md`), and never conclude from truncated output.

## Hard rules

- Read-only and heuristic: never claim `hogan-xlsx` proves exact cell coordinates, formula recalculation, visual layout, or edit safety.
- Use a general spreadsheet tool for uniform data lists, CSV/TSV, exact coordinates/formulas, or editing workbooks.
- Never read legacy binary `.xls` directly; ask the user to save a `.xlsx` copy from Excel.
- Never commit external `.xlsx` files or proprietary specifications to this repository; all test workbooks are generated synthetically in Rust code.

## Repository layout

```text
Cargo.toml                        hogan-xlsx crate (lib + cli feature + hogan-xlsx bin)
src/lib.rs                        Public library API (read_path, read_bytes, Options, Limits)
src/main.rs                       CLI entrypoint (gated on cli feature)
src/package.rs, book.rs, xml.rs   Minimal bounded read-only OOXML loader
src/hogan.rs, drawings.rs         Grid-paper segmentation, tables/KV/notes, shapes & comments
src/hogan_tests.rs, tests/cli.rs  Synthetic unit and CLI integration tests
skills/hogan-xlsx-md/SKILL.md     Agent Skill instructions
scripts/hygiene.sh, hygiene.py    Working-tree and git-history secret/path guard
```

## Develop

```sh
scripts/hygiene.sh --self-test
scripts/hygiene.sh
scripts/hygiene.sh --history
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo build --no-default-features
cargo test
```

## 中文摘要

用 `npx skills add jieyuexing/hogan-xlsx-md-skill` 安装 Skill，或把 `skills/hogan-xlsx-md/` 复制到 Agent 的 skill 目录，先读 `SKILL.md`。CLI 用 `cargo install --locked --git https://github.com/jieyuexing/hogan-xlsx-md-skill --tag v0.1.1` 安装；缺二进制时只把安装命令告诉用户，不要擅自执行安装。默认 `hogan-xlsx <file.xlsx>` 输出纯 Markdown；`--format json` 输出结构化结果（含每张表的 `rawCols` 与 `compressedColsMax`，可用于判断是不是方眼紙）。普通数据清单、需要精确坐标或改表时走通用表格工具；遇 `.xls` 提示用户在 Excel 另存为 `.xlsx`；仓库内只放代码生成的合成夹具，不入库外部 `.xlsx`。
