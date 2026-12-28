//! Measures `stint fetch` against `lightpanda fetch` on Lightpanda's own
//! demo corpus, served from this machine so the network is not what is
//! measured.
//!
//! Each page is loaded by both engines `--runs` times, interleaved, as the
//! processes a user runs. What is reported is the median wall time of a
//! load and the peak resident memory of the process, with how many loads
//! ended well.

mod corpus;
mod download;
mod measure;
mod report;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Parser;
use measure::Engine;
use report::{PageResult, Results, Stats, Total};
use stint_testing::{FixtureServer, Route};

/// The workspace root, for what lives under `benchmarks/`.
fn workspace() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("the workspace above this crate")
}

#[derive(Parser)]
#[command(
    name = "stint-bench",
    version,
    about = "Measures `stint fetch` against Lightpanda on its demo corpus"
)]
struct Args {
    /// The `stint` binary to measure. The one beside this program by default.
    #[arg(long, value_name = "PATH")]
    stint: Option<PathBuf>,
    /// The Lightpanda binary to measure. 1.0.11 is downloaded by default.
    #[arg(long, value_name = "PATH")]
    lightpanda: Option<PathBuf>,
    /// Include Blood Browser using its native executable.
    #[arg(long, value_name = "PATH")]
    blood: Option<PathBuf>,
    /// The demo site's `public` directory. It is downloaded by default.
    #[arg(long, value_name = "DIR")]
    site: Option<PathBuf>,
    /// Where downloads are kept.
    #[arg(long, value_name = "DIR", default_value = "benchmarks/.cache")]
    cache: PathBuf,
    /// Loads of each page by each engine.
    #[arg(long, default_value_t = 5)]
    runs: usize,
    /// Amiibo pages to include, in name order.
    #[arg(long, default_value_t = 10)]
    amiibo: usize,
    /// Only the pages whose path contains this.
    #[arg(long, value_name = "TEXT")]
    only: Option<String>,
    /// Wait setting in milliseconds for both engines, including timed runs.
    #[arg(long, value_name = "MS", default_value_t = 800)]
    settle: u64,
    /// Where to write the results as JSON. `none` keeps them on screen.
    #[arg(
        long,
        value_name = "FILE",
        default_value = "benchmarks/results/latest.json"
    )]
    json: PathBuf,
    /// Give up on a load after this many seconds.
    #[arg(long, default_value_t = 30)]
    timeout: u64,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("stint-bench: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = Args::parse();
    let cache = absolute(&args.cache);
    let public = match &args.site {
        Some(site) => site.clone(),
        None => download::demo(&cache)?,
    };
    let lightpanda = match &args.lightpanda {
        Some(path) => path.clone(),
        None => download::lightpanda(&cache)?,
    };
    let stint = args.stint.unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("stint")))
            .expect("where this program is")
    });
    let mut engines = vec![
        Engine {
            name: "stint",
            binary: stint,
        },
        Engine {
            name: "lightpanda",
            binary: lightpanda,
        },
    ];
    if args.runs == 0 {
        return Err("--runs must be positive".into());
    }
    if let Some(binary) = args.blood {
        engines.push(Engine {
            name: "blood",
            binary,
        });
    }
    for engine in &engines {
        if !engine.binary.is_file() {
            return Err(format!(
                "{} is not there; build it with `cargo build --release -p stint-cli -p stint-bench`",
                engine.binary.display()
            ));
        }
    }

    let pages = corpus::pages(&public, args.amiibo, args.only.as_deref());
    if pages.is_empty() {
        return Err(format!("no pages in {}", public.display()));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let server = runtime
        .block_on(FixtureServer::start(vec![(
            "/",
            Route::Directory {
                root: public.clone(),
            },
        )]))
        .map_err(|error| error.to_string())?;
    eprintln!(
        "{} pages from {} on {}, {} runs each",
        pages.len(),
        public.display(),
        server.base(),
        args.runs
    );

    let settle = args.settle.to_string();
    let stint_args = ["--settle", settle.as_str()];
    let lp_args = ["--wait-until", "settled", "--wait-ms", settle.as_str()];
    let blood_args = ["--wait-until", "settled", "--settle-ms", settle.as_str()];
    let flags = [
        stint_args.as_slice(),
        lp_args.as_slice(),
        blood_args.as_slice(),
    ];
    let timeout = Duration::from_secs(args.timeout);
    let first = format!("{}{}", server.base(), pages[0].path);
    for (engine, extra) in engines.iter().zip(flags) {
        if !measure::load(engine, &first, extra, timeout).ok {
            return Err(format!("{} failed its warmup on {first}", engine.name));
        }
    }
    let mut measured = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let url = format!("{}{}", server.base(), page.path);
        let mut samples = vec![vec![]; engines.len()];
        for run in 0..args.runs {
            // Rotate the starting process across pages and repetitions.
            for offset in 0..engines.len() {
                let i = (index + run + offset) % engines.len();
                samples[i].push(measure::load(&engines[i], &url, flags[i], timeout));
            }
        }
        let compare = |i: usize| {
            samples[0]
                .iter()
                .zip(&samples[i])
                .rev()
                .find(|(a, b)| a.ok && b.ok)
                .map_or((false, None), |(a, b)| report::compare(&a.html, &b.html))
        };
        let (same_dom, differs_at) = compare(1);
        let same_blood = (engines.len() == 3).then(|| compare(2).0);
        let engines = engines
            .iter()
            .zip(&samples)
            .map(|(engine, s)| Stats::of(engine.name, s))
            .collect();
        measured.push(PageResult {
            path: page.path.clone(),
            bytes: page.bytes,
            engines,
            same_dom,
            differs_at,
            same_blood,
        });
    }
    let results = Results {
        date: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs().to_string())
            .unwrap_or_default(),
        platform: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        runs: args.runs,
        stint: version(&engines[0].binary, "--version"),
        lightpanda: version(&engines[1].binary, "version"),
        blood: engines.get(2).map(|e| version(&e.binary, "version")),
        settle_ms: args.settle,
        total: Total::of(&measured),
        pages: measured,
    };
    print!("{}", report::markdown(&results));
    if args.json != std::path::Path::new("none") {
        let path = absolute(&args.json);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let json = serde_json::to_string_pretty(&results).map_err(|error| error.to_string())?;
        std::fs::write(&path, json).map_err(|error| error.to_string())?;
        eprintln!("results written to {}", path.display());
    }
    server.stop();
    Ok(())
}

/// A path under the workspace unless it already is somewhere.
fn absolute(path: &std::path::Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace().join(path)
    }
}

/// What a binary says when asked its version.
fn version(binary: &std::path::Path, argument: &str) -> String {
    let output = Command::new(binary).arg(argument).output().ok();
    let said = output.map(|output| {
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        text
    });
    said.and_then(|text| {
        text.lines()
            .find(|line| !line.trim().is_empty())
            .map(str::to_owned)
    })
    .unwrap_or_else(|| "unknown".to_owned())
}
