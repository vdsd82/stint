//! The `stint-codegen` command: read Web IDL, write the Rust that binds it.
//!
//! ```text
//! stint-codegen [--out FILE] [--check] [--known NAME]... FILE|DIR...
//! ```
//!
//! A directory contributes its `.widl` files, in name order. Without
//! `--out`, the Rust goes to standard output. With `--check`, the Rust is
//! compared with what `--out` names instead of written, and the exit code
//! is 1 when they differ. An interface the IDL refers to but does not
//! describe must be named with `--known`, as wrapping document nodes.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("stint-codegen: {message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let mut out: Option<PathBuf> = None;
    let mut check = false;
    let mut known: BTreeSet<String> = BTreeSet::new();
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => {
                out = Some(args.next().ok_or("--out needs a file")?.into());
            }
            "--check" => check = true,
            "--known" => {
                known.insert(args.next().ok_or("--known needs a name")?);
            }
            "--help" | "-h" => {
                println!("{}", help());
                return Ok(ExitCode::SUCCESS);
            }
            "--version" | "-V" => {
                println!("stint-codegen {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    if inputs.is_empty() {
        return Err(format!("no IDL given\n\n{}", help()));
    }
    let files = collect(&inputs)?;
    let texts: Vec<(String, String)> = files
        .iter()
        .map(|file| {
            std::fs::read_to_string(file)
                .map(|text| (file.display().to_string(), text))
                .map_err(|e| format!("{}: {e}", file.display()))
        })
        .collect::<Result<_, _>>()?;
    let named: Vec<String> = known.into_iter().collect();
    let wraps: Vec<(&str, stint_codegen::Wrapper)> = named
        .iter()
        .map(|name| (name.as_str(), stint_codegen::Wrapper::Node))
        .collect();
    let sources: Vec<(&str, &str)> = texts
        .iter()
        .map(|(file, text)| (file.as_str(), text.as_str()))
        .collect();
    let rust = stint_codegen::bindings(
        &sources,
        &stint_codegen::Config {
            known: &wraps,
            kept: &[],
        },
    )
    .map_err(|error| error.to_string())?;
    let Some(out) = out else {
        print!("{rust}");
        return Ok(ExitCode::SUCCESS);
    };
    if check {
        return match std::fs::read_to_string(&out) {
            Ok(current) if current == rust => Ok(ExitCode::SUCCESS),
            _ => {
                eprintln!("{} is not what the IDL says", out.display());
                Ok(ExitCode::from(1))
            }
        };
    }
    std::fs::write(&out, rust).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// The files to read: a directory's `.widl` files in name order, and
/// every other path as it is.
fn collect(inputs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for input in inputs {
        if !input.is_dir() {
            files.push(input.clone());
            continue;
        }
        let entries = std::fs::read_dir(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let mut found: Vec<PathBuf> = entries
            .map_while(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "widl"))
            .collect();
        found.sort();
        if found.is_empty() {
            return Err(format!("{} has no .widl files", input.display()));
        }
        files.extend(found);
    }
    Ok(files)
}

fn help() -> &'static str {
    "Read Web IDL, write the Rust that binds it.

USAGE:
    stint-codegen [OPTIONS] <FILE|DIR>...

ARGS:
    <FILE|DIR>...  IDL files, or directories whose .widl files to read

OPTIONS:
        --out <FILE>    Write here rather than to standard output
        --check         Compare with <FILE> instead of writing; exit 1 if they differ
        --known <NAME>  An interface the IDL uses but does not describe, whose instances are nodes
    -h, --help          Print help
    -V, --version       Print version"
}
