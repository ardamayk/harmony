//! repair-artist-credits: an offline, report-first Managed Library credit
//! repair (server/cmd/repair-artist-credits). Stop the Music Server first.

use earthly_music_server::modules::managed_import::credit_repair;
use std::process::ExitCode;

const USAGE: &str = "Usage of repair-artist-credits:
  -apply
    \tapply repairs; stop the Music Server first
  -backup string
    \tnew SQLite backup path (required with --apply)
  -db string
    \texisting SQLite database (required; never migrated)
  -managed-root string
    \tauthoritative Managed Storage root (required)";

#[derive(Default)]
struct Options {
    database: String,
    root: String,
    apply: bool,
    backup: String,
}

/// Go's flag package: `-name value`, `--name=value`, boolean `-apply`.
fn parse(args: &[String]) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let Some(flag) = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')) else {
            return Err(
                "--db and --managed-root are required; stop the Music Server before running"
                    .to_owned(),
            );
        };
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (flag, None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("flag needs an argument: -{name}"))
        };
        match name {
            "h" | "help" => return Ok(None),
            "db" => options.database = value()?,
            "managed-root" => options.root = value()?,
            "backup" => options.backup = value()?,
            "apply" => {
                options.apply = match inline.as_deref() {
                    None | Some("true" | "1") => true,
                    Some("false" | "0") => false,
                    Some(other) => {
                        return Err(format!("invalid boolean value {other:?} for -apply"));
                    }
                }
            }
            other => return Err(format!("flag provided but not defined: -{other}")),
        }
        index += 1;
    }
    Ok(Some(options))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[String]) -> Result<(), String> {
    let options = match parse(args) {
        Ok(Some(options)) => options,
        Ok(None) => {
            eprintln!("{USAGE}");
            return Ok(());
        }
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return Err(error);
        }
    };
    if options.database.trim().is_empty() || options.root.trim().is_empty() {
        return Err(
            "--db and --managed-root are required; stop the Music Server before running".to_owned(),
        );
    }
    if options.apply && options.backup.trim().is_empty() {
        return Err("--apply requires --backup pointing to a new file".to_owned());
    }
    if !options.apply && !options.backup.is_empty() {
        return Err("--backup requires --apply; default mode only reports".to_owned());
    }
    let mut report = credit_repair::preview(&options.database, &options.root).await?;
    let applied = if options.apply {
        report.apply(&options.backup).await
    } else {
        Ok(())
    };
    let encoded = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    println!("{encoded}");
    applied
}
