//! The `stint` command line.

use std::process::ExitCode;
use std::sync::LazyLock;

use clap::{Parser, Subcommand};

use browsing::Browsing;
use door::Listen;
use picture::{Paper, Picture};

mod actions;
mod agent;
mod api;
mod audit;
mod bidi;
mod brand;
mod browsing;
mod cdp;
mod chunks;
mod client;
mod contract;
mod crawl;
mod door;
mod engine;
mod fetch;
mod http;
mod mcp;
mod openapi;
mod paint;
mod picture;
mod query;
mod relay;
mod render;
mod saving;
mod sdk;
mod service;
mod snapshot;
mod tab;
mod watch;
mod webdriver;

/// Counts what each page holds, for `--max-memory`.
#[global_allocator]
static ALLOCATOR: stint_js::Counting = stint_js::Counting;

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
    /// Save a picture of a page: its first screen, all of it, or one element.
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
        #[command(flatten)]
        browsing: Box<Browsing>,
        /// The size of the window the page is laid out for.
        #[arg(long, value_name = "WxH", default_value = "1280x720", value_parser = picture::viewport)]
        viewport: (u32, u32),
        #[command(flatten)]
        picture: Picture,
    },
    /// Save a page as a PDF, in one piece or laid out on paper.
    Pdf {
        url: String,
        #[arg(short, long)]
        output: std::path::PathBuf,
        /// Keep running the page's timers for this long after it has loaded.
        /// A page with none left does not wait.
        #[arg(long, value_name = "MS", default_value_t = render::SETTLE_MS)]
        settle: u64,
        #[command(flatten)]
        browsing: Box<Browsing>,
        /// The size of the window the page is laid out for.
        #[arg(long, value_name = "WxH", default_value = "1280x720", value_parser = picture::viewport)]
        viewport: (u32, u32),
        #[command(flatten)]
        paper: Paper,
    },
    /// Serve MCP tools over standard input and output.
    Mcp {
        /// Write the files that pages give into this directory, and tell the
        /// client where. They are only kept in memory otherwise.
        #[arg(long, value_name = "DIR")]
        download_dir: Option<std::path::PathBuf>,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Save the file at an address, or the one a click on a page gives.
    Download {
        #[command(flatten)]
        download: Box<saving::Download>,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Say what is amiss with a page: search, accessibility, performance
    /// and security.
    Audit {
        #[command(flatten)]
        audit: Box<audit::Audit>,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Print a site's brand as JSON: name, logos, colors, fonts, profiles
    /// elsewhere, and what it says of the company.
    Brand {
        #[command(flatten)]
        brand: Box<brand::Brand>,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Print what has changed on a page since it was last read. Exits with 1
    /// if anything has.
    Watch {
        #[command(flatten)]
        watch: Box<watch::Watch>,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Print a script that completes this command's words in a shell.
    Completions { shell: clap_complete::Shell },
    /// Extract structured data or Markdown from the rendered document.
    Query {
        url: String,
        #[arg(long,default_value="text",value_parser=["text","html","links","metadata","structured","markdown","tables","snapshot","map"])]
        format: String,
        #[arg(long)]
        selector: Option<String>,
        /// For `map`: whether to add the addresses the site's sitemaps list.
        #[arg(long, value_enum, value_name = "WHICH", conflicts_with = "selector")]
        sitemap: Option<crawl::Sitemap>,
        /// Keep running the page's timers for this long after it has loaded.
        /// A page with none left does not wait.
        #[arg(long, value_name = "MS", default_value_t = 0)]
        settle: u64,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Run a local JavaScript file inside a page and print its JSON result.
    Run {
        file: std::path::PathBuf,
        #[arg(long, default_value = "about:blank")]
        url: String,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Evaluate a script in the loaded page and print its JSON result.
    Eval {
        url: String,
        #[arg(long)]
        script: String,
        #[command(flatten)]
        browsing: Box<Browsing>,
    },
    /// Serve WebDriver, MCP and JSON extraction over HTTP.
    #[command(alias = "webdriver")]
    Serve {
        #[arg(long, default_value_t = 4444)]
        port: u16,
        #[command(flatten)]
        browsing: Box<Browsing>,
        #[command(flatten)]
        listen: Box<Listen>,
    },
    /// Serve DevTools and WebDriver BiDi, for Playwright and Puppeteer.
    Cdp {
        #[arg(long, default_value_t = 9222)]
        port: u16,
        #[command(flatten)]
        browsing: Box<Browsing>,
        #[command(flatten)]
        listen: Box<Listen>,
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
            browsing,
            viewport,
            picture,
        } => browsing.with(|| {
            let shot = render::Shot {
                format,
                full: full_page,
                fit: settle > 0,
                picture,
                paper: Paper::default(),
            };
            render::run(&url, output, viewport, settle, &shot)
        }),
        Command::Pdf {
            url,
            output,
            settle,
            browsing,
            viewport,
            paper,
        } => browsing.with(|| {
            let shot = render::Shot {
                fit: settle > 0,
                paper,
                ..render::Shot::of("pdf")
            };
            render::run(&url, output, viewport, settle, &shot)
        }),
        Command::Serve {
            port,
            mut browsing,
            listen,
        } => match listen.begin(port, &mut browsing) {
            Ok((listener, door)) => browsing.with(|| http::serve(listener, door)),
            Err(error) => wrong(&error),
        },
        Command::Mcp {
            download_dir,
            browsing,
        } => browsing.with(|| mcp::serve(download_dir)),
        Command::Download { download, browsing } => browsing.with(|| download.run()),
        Command::Audit { audit, browsing } => browsing.with(|| audit.run()),
        Command::Brand { brand, browsing } => browsing.with(|| brand.run()),
        Command::Watch { watch, browsing } => browsing.with(|| watch.run()),
        Command::Completions { shell } => {
            let mut command = <Cli as clap::CommandFactory>::command();
            clap_complete::generate(shell, &mut command, "stint", &mut std::io::stdout());
            ExitCode::SUCCESS
        }
        Command::Query {
            url,
            format,
            selector,
            sitemap,
            settle,
            browsing,
        } => match sitemap {
            Some(_) if format != "map" => wrong("--sitemap is for --format map"),
            Some(sitemap) => browsing.with(|| query::map(&url, sitemap, settle)),
            None => browsing.with(|| query::run(url, &format, selector.as_deref(), None, settle)),
        },
        Command::Run {
            file,
            url,
            browsing,
        } => match std::fs::read_to_string(&file) {
            Ok(source) => browsing.with(|| query::run(url, "", None, Some(source), 0)),
            Err(e) => wrong(&format!("{}: {e}", file.display())),
        },
        Command::Eval {
            url,
            script,
            browsing,
        } => browsing.with(|| query::run(url, "", None, Some(script), 0)),
        Command::Cdp {
            port,
            mut browsing,
            listen,
        } => match listen.begin(port, &mut browsing) {
            Ok((listener, door)) => browsing.with(|| cdp::serve(listener, &door)),
            Err(error) => wrong(&error),
        },
    }
}

/// Say what stopped the command.
fn wrong(error: &str) -> ExitCode {
    eprintln!("stint: {error}");
    ExitCode::FAILURE
}
