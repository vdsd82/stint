//! Which pages of the demo site the benchmark loads: the ones Lightpanda
//! measures itself on, and a sample of the rest.

use std::path::Path;

/// A page of the corpus.
#[derive(Clone, Debug)]
pub struct Page {
    /// The path on the server, starting with a slash.
    pub path: String,
    /// The size of the document on disk.
    pub bytes: u64,
}

/// The pages to load: Lightpanda's own benchmark pages first, then the
/// first `amiibo` of its crawl corpus and ten of its rendering tests.
pub fn pages(public: &Path, amiibo: usize, only: Option<&str>) -> Vec<Page> {
    let mut pages = Vec::new();
    let mut add = |path: &str| {
        let file = file_of(public, path);
        if let Some(bytes) = file
            .and_then(|file| std::fs::metadata(file).ok())
            .map(|data| data.len())
            && only.is_none_or(|text| path.contains(text))
        {
            pages.push(Page {
                path: path.to_owned(),
                bytes,
            });
        }
    };
    for path in [
        "/",
        "/amiibo/",
        "/campfire-commerce/",
        "/browser-bench/",
        "/large_stylesheet.html",
        "/sync_block.html",
        "/dynamic_scripts/",
        "/magic8ball/",
        "/cache.html",
        "/editing.html",
    ] {
        add(path);
    }
    let mut names = html_in(&public.join("amiibo"));
    names.sort();
    names.truncate(amiibo);
    for name in names {
        add(&format!("/amiibo/{name}"));
    }
    let mut perf = html_below(&public.join("perf"), "perf");
    perf.sort();
    perf.truncate(10);
    for path in perf {
        add(&format!("/{path}"));
    }
    pages
}

/// The file a path serves: itself, or the index of a directory.
fn file_of(public: &Path, path: &str) -> Option<std::path::PathBuf> {
    let file = public.join(path.trim_start_matches('/'));
    if file.is_dir() {
        return Some(file.join("index.html"));
    }
    Some(file)
}

/// The HTML files directly in `directory`, by name.
fn html_in(directory: &Path) -> Vec<String> {
    std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".html"))
        .collect()
}

/// The HTML files under `directory`, as paths from the site's root.
fn html_below(directory: &Path, prefix: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let under = format!("{prefix}/{name}");
        if path.is_dir() {
            found.extend(html_below(&path, &under));
        } else if name.ends_with(".html") {
            found.push(under);
        }
    }
    found
}
