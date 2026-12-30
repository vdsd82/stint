//! The `stint` command line.

use std::process::ExitCode;
use std::sync::LazyLock;

use clap::{Parser, Subcommand};

mod actions;
mod api;
mod bidi;
mod cdp;
mod client;
mod contract;
mod crawl;
mod fetch;
mod http;
mod mcp;
mod openapi;
mod paint;
mod query;
mod render;
mod sdk;
mod service;
mod snapshot;
mod tab;
mod webdriver;

/// The version, with the V8 it runs pages on. The command's name goes
/// before it.
static LONG_VERSION: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} (v8 {})",
        stint_core::VERSION,
        stint_js::Engine::v8_version()
    )
});

#[derive(Parser)]
#[command(
    name = "stint",
    about = "A headless browser engine: loads pages, runs their scripts, and hands back what they left behind.",
    version,
    long_version = LONG_VERSION.as_str(),
    propagate_version = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Load pages and print what their scripts left behind.
    Fetch(Box<fetch::Fetch>),
    /// Describe the GET endpoints pages used, and write a typed client.
    Api(api::Api),
    /// Document and test saved API reports offline.
    #[command(subcommand)]
    Contract(contract::Command),
    /// Read saved HTML from stdin and print text. No scripts or network.
    Extract,
    /// Save the first screen of a static DOM snapshot with the native renderer.
    Screenshot {
        url: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
        #[arg(long,default_value="png",value_parser=["png","jpeg"])]
        format: String,
        /// Keep running the page's timers for this long after it has loaded.
        /// A page with none left does not wait.
        #[arg(long, value_name = "MS", default_value_t = render::SETTLE_MS)]
        settle: u64,
        /// Picture the whole page, not only its first screen.
        #[arg(long)]
        full_page: bool,
    },
    /// Print the static DOM to a new PDF with the native renderer.
    Pdf {
        url: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
        /// Keep running the page's timers for this long after it has loaded.
        /// A page with none left does not wait.
        #[arg(long, value_name = "MS", default_value_t = render::SETTLE_MS)]
        settle: u64,
    },
    /// Serve MCP tools over standard input and output.
    Mcp {
        /// Show what the pages' `iframe` elements show, as frames of their
        /// own: text and HTML then hold it where the page shows it.
        #[arg(long)]
        frames: bool,
        /// Obey each host's `robots.txt`: do not ask for what it refuses a
        /// crawler, and leave between requests the wait it asks for.
        #[arg(long)]
        obey_robots: bool,
    },
    /// Extract structured data or Markdown from the rendered document.
    Query {
        url: String,
        #[arg(long,default_value="text",value_parser=["text","html","links","metadata","structured","markdown","tables","snapshot"])]
        format: String,
        #[arg(long)]
        selector: Option<String>,
        /// Keep running the page's timers for this long after it has loaded.
        /// A page with none left does not wait.
        #[arg(long, value_name = "MS", default_value_t = 0)]
        settle: u64,
        /// Show what the pages' `iframe` elements show, as frames of their
        /// own: text and HTML then hold it where the page shows it.
        #[arg(long)]
        frames: bool,
        /// Obey each host's `robots.txt`: do not ask for what it refuses a
        /// crawler, and leave between requests the wait it asks for.
        #[arg(long)]
        obey_robots: bool,
    },
    /// Run a local JavaScript file inside a page and print its JSON result.
    Run {
        file: std::path::PathBuf,
        #[arg(long, default_value = "about:blank")]
        url: String,
    },
    /// Evaluate a script in the loaded page and print its JSON result.
    Eval {
        url: String,
        #[arg(long)]
        script: String,
    },
    /// Serve WebDriver, MCP and JSON extraction on IPv4 loopback.
    #[command(alias = "webdriver")]
    Serve {
        #[arg(long, default_value_t = 4444)]
        port: u16,
        /// Show what the pages' `iframe` elements show, as frames of their
        /// own: text and HTML then hold it where the page shows it.
        #[arg(long)]
        frames: bool,
        /// Obey each host's `robots.txt`: do not ask for what it refuses a
        /// crawler, and leave between requests the wait it asks for.
        #[arg(long)]
        obey_robots: bool,
        /// Answer only requests that carry this, as `Authorization: Bearer`.
        /// `STINT_TOKEN` says the same without showing it in the process list.
        #[arg(long)]
        token: Option<String>,
    },
    /// Serve local DevTools and WebDriver BiDi endpoints on 127.0.0.1.
    Cdp {
        #[arg(long, default_value_t = 9222)]
        port: u16,
        /// Show what the pages' `iframe` elements show, as frames of their
        /// own: text and HTML then hold it where the page shows it.
        #[arg(long)]
        frames: bool,
        /// Obey each host's `robots.txt`: do not ask for what it refuses a
        /// crawler, and leave between requests the wait it asks for.
        #[arg(long)]
        obey_robots: bool,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Extract => {
            use std::io::Read;
            let mut html = Vec::new();
            if let Err(e) = std::io::stdin().read_to_end(&mut html) {
                eprintln!("stint: {e}");
                return ExitCode::FAILURE;
            }
            let doc = stint_dom::parse_html(&html).document;
            let styles = stint_dom::Styles::in_document(&doc, stint_core::DEFAULT_VIEWPORT);
            print!("{}", stint_dom::to_visible_text(&doc, &styles));
            ExitCode::SUCCESS
        }
        Command::Fetch(args) => fetch::run(&args),
        Command::Api(args) => api::run(&args),
        Command::Contract(args) => contract::run(args),
        Command::Screenshot {
            url,
            output,
            format,
            settle,
            full_page,
        } => render::run(url, output, &format, settle, full_page),
        Command::Pdf {
            url,
            output,
            settle,
        } => render::run(url, output, "pdf", settle, false),
        Command::Serve {
            port,
            frames,
            obey_robots,
            token,
        } => {
            tab::Tab::show_frames(frames);
            tab::Tab::obey_robots(obey_robots);
            http::serve(port, token.or_else(|| std::env::var("STINT_TOKEN").ok()))
        }
        Command::Mcp {
            frames,
            obey_robots,
        } => {
            tab::Tab::show_frames(frames);
            tab::Tab::obey_robots(obey_robots);
            mcp::serve()
        }
        Command::Query {
            url,
            format,
            selector,
            settle,
            frames,
            obey_robots,
        } => {
            tab::Tab::show_frames(frames);
            tab::Tab::obey_robots(obey_robots);
            query::run(url, &format, selector.as_deref(), None, settle)
        }
        Command::Run { file, url } => match std::fs::read_to_string(&file) {
            Ok(source) => query::run(url, "", None, Some(source), 0),
            Err(e) => {
                eprintln!("stint: {}: {e}", file.display());
                ExitCode::FAILURE
            }
        },
        Command::Eval { url, script } => query::run(url, "", None, Some(script), 0),
        Command::Cdp {
            port,
            frames,
            obey_robots,
        } => {
            tab::Tab::show_frames(frames);
            tab::Tab::obey_robots(obey_robots);
            cdp::serve(port)
        }
    }
}
