use clap::{Parser, ValueEnum};
use hogan_xlsx::{Format, Options, StrikeMode, read_path, summarize_path, truncate_markdown_lines};
use serde_json::Value;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const DEFAULT_MAX_BYTES: usize = 262_144;

#[derive(Clone, Copy, ValueEnum)]
enum CliFormat {
    Markdown,
    Json,
}

impl From<CliFormat> for Format {
    fn from(value: CliFormat) -> Self {
        match value {
            CliFormat::Markdown => Self::Markdown,
            CliFormat::Json => Self::Json,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliStrike {
    Strip,
    Mark,
    Keep,
}

impl From<CliStrike> for StrikeMode {
    fn from(value: CliStrike) -> Self {
        match value {
            CliStrike::Strip => Self::Strip,
            CliStrike::Mark => Self::Mark,
            CliStrike::Keep => Self::Keep,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "hogan-xlsx",
    version,
    about = "Read-only grid-paper (方眼紙) XLSX layout compression to Markdown and JSON"
)]
struct Cli {
    /// Path to the saved .xlsx workbook.
    source: PathBuf,
    /// Limit to these sheets (repeatable, at most 64).
    #[arg(long = "sheet")]
    sheets: Vec<String>,
    /// Output format: pure Markdown (default) or structured JSON.
    #[arg(long, value_enum, default_value_t = CliFormat::Markdown)]
    format: CliFormat,
    /// Struck-through text: strip (default), mark as ~~text~~, or keep.
    #[arg(long, value_enum, default_value_t = CliStrike::Strip)]
    strike: CliStrike,
    /// Include hidden sheets and rows, and comments/shapes anchored on hidden rows.
    #[arg(long)]
    include_hidden: bool,
    /// Skip floating shapes and comments.
    #[arg(long)]
    no_callouts: bool,
    /// Append stored formulas as [=formula].
    #[arg(long)]
    formulas: bool,
    /// Maximum stdout bytes (default 262144; 0 for unlimited).
    #[arg(long, default_value_t = DEFAULT_MAX_BYTES, value_name = "N")]
    max_bytes: usize,
    /// Print per-sheet dimensions, counts, and estimated output size without sheet bodies.
    #[arg(long)]
    summary: bool,
}

fn truncation_notice(stopped: usize, total: usize) -> String {
    format!(
        "> Truncated: output stopped at {stopped} of {total} bytes; run --summary, then --sheet NAME, or pass --max-bytes 0 and redirect to a file.\n"
    )
}

fn run(cli: Cli) -> hogan_xlsx::Result<()> {
    let format: Format = cli.format.into();
    let options = Options {
        sheets: cli.sheets,
        format,
        strike: cli.strike.into(),
        include_hidden: cli.include_hidden,
        include_callouts: !cli.no_callouts,
        include_formulas: cli.formulas,
        max_output_bytes: match (cli.summary, format, cli.max_bytes) {
            (false, Format::Json, n) if n > 0 => Some(n),
            _ => None,
        },
        ..Options::default()
    };

    let mut stdout = io::stdout().lock();
    if cli.summary {
        let summary = summarize_path(&cli.source, &options)?;
        match format {
            Format::Markdown => {
                let text = summary.as_str().unwrap_or_default();
                stdout.write_all(text.as_bytes())?;
            }
            Format::Json => {
                serde_json::to_writer(&mut stdout, &summary)?;
                stdout.write_all(b"\n")?;
            }
        }
        stdout.flush()?;
        return Ok(());
    }

    let report = read_path(&cli.source, &options)?;
    match format {
        Format::Markdown => {
            let markdown = report["markdown"].as_str().unwrap_or_default();
            let total = markdown.len();
            if cli.max_bytes > 0 && total > cli.max_bytes {
                // Reserve space for the footer so total stdout stays within --max-bytes when possible.
                let placeholder = truncation_notice(cli.max_bytes, total);
                let budget = cli.max_bytes.saturating_sub(placeholder.len());
                let kept = truncate_markdown_lines(markdown, budget);
                let note = truncation_notice(kept.len(), total);
                stdout.write_all(kept.as_bytes())?;
                stdout.write_all(note.as_bytes())?;
                let _ = writeln!(
                    io::stderr(),
                    "warning: output truncated at {} of {} bytes (--max-bytes {}); run --summary, then --sheet NAME, or pass --max-bytes 0",
                    kept.len(),
                    total,
                    cli.max_bytes
                );
            } else {
                stdout.write_all(markdown.as_bytes())?;
                if !markdown.ends_with('\n') {
                    stdout.write_all(b"\n")?;
                }
            }
        }
        Format::Json => {
            serde_json::to_writer(&mut stdout, &report)?;
            stdout.write_all(b"\n")?;
            if report.get("truncated").and_then(Value::as_bool) == Some(true) {
                let _ = writeln!(
                    io::stderr(),
                    "warning: JSON output truncated to fit --max-bytes {}; run --summary, then --sheet NAME, or pass --max-bytes 0",
                    cli.max_bytes
                );
            }
        }
    }
    stdout.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(io::stderr(), "{err}");
            ExitCode::from(1)
        }
    }
}
