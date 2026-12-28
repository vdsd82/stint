//! The results of a run: a table to read, and JSON to keep.

use serde::Serialize;

use crate::measure::Sample;

/// Everything about a run.
#[derive(Serialize)]
pub struct Results {
    pub date: String,
    pub platform: String,
    pub runs: usize,
    pub stint: String,
    pub lightpanda: String,
    pub blood: Option<String>,
    /// Wait setting used for both engines, in milliseconds.
    pub settle_ms: u64,
    pub pages: Vec<PageResult>,
    pub total: Total,
}

/// One page, by both engines. Stint first.
#[derive(Serialize)]
pub struct PageResult {
    pub path: String,
    pub bytes: u64,
    pub engines: Vec<Stats>,
    pub same_blood: Option<bool>,
    /// Whether Stint's document is Lightpanda's, whitespace aside.
    pub same_dom: bool,
    /// Where the two documents part, in bytes, when they do.
    pub differs_at: Option<usize>,
}

/// How one engine got on with one page.
#[derive(Clone, Serialize)]
pub struct Stats {
    pub engine: &'static str,
    pub median_ms: u128,
    pub cpu_ms: Option<u128>,
    pub min_ms: u128,
    pub max_ms: u128,
    /// The largest resident set of any run, in bytes.
    pub peak_rss: Option<u64>,
    pub ok: usize,
    pub runs: usize,
}

impl Stats {
    pub fn of(engine: &'static str, samples: &[Sample]) -> Self {
        let good: Vec<&Sample> = samples.iter().filter(|sample| sample.ok).collect();
        let median = |values: Vec<u128>| {
            let mut values = values;
            values.sort_unstable();
            values.get(values.len() / 2).copied()
        };
        Self {
            engine,
            median_ms: median(good.iter().map(|sample| sample.millis).collect()).unwrap_or(0),
            cpu_ms: median(
                good.iter()
                    .filter_map(|sample| sample.cpu_ms)
                    .collect::<Vec<_>>(),
            ),
            min_ms: good.iter().map(|sample| sample.millis).min().unwrap_or(0),
            max_ms: good.iter().map(|sample| sample.millis).max().unwrap_or(0),
            peak_rss: good.iter().filter_map(|sample| sample.peak_rss).max(),
            ok: good.len(),
            runs: samples.len(),
        }
    }
}

/// The whole corpus, by both engines.
#[derive(Serialize)]
pub struct Total {
    /// The sum of the pages' medians, in milliseconds.
    pub median_ms: Vec<u128>,
    /// The sum of the pages' medians of processor time, in milliseconds.
    pub cpu_ms: Vec<Option<u128>>,
    /// The largest resident set any page reached, in bytes.
    pub peak_rss: Vec<Option<u64>>,
    /// Loads that ended well, out of all of them.
    pub ok: Vec<usize>,
    /// Lightpanda's time over Stint's: above one means Stint was faster.
    pub faster_by: f64,
    /// Pages whose document was Lightpanda's, whitespace aside.
    pub same_dom: usize,
    pub same_blood: Option<usize>,
}

impl Total {
    pub fn of(pages: &[PageResult]) -> Self {
        let indices = 0..pages[0].engines.len();
        let median_ms: Vec<u128> = indices
            .clone()
            .map(|i| pages.iter().map(|page| page.engines[i].median_ms).sum())
            .collect();
        Self {
            faster_by: median_ms[1] as f64 / median_ms[0].max(1) as f64,
            same_blood: (median_ms.len() == 3).then(|| {
                pages
                    .iter()
                    .filter(|page| page.same_blood == Some(true))
                    .count()
            }),
            median_ms,
            cpu_ms: indices
                .clone()
                .map(|i| pages.iter().map(|page| page.engines[i].cpu_ms).sum())
                .collect(),
            peak_rss: indices
                .clone()
                .map(|i| {
                    pages
                        .iter()
                        .filter_map(|page| page.engines[i].peak_rss)
                        .max()
                })
                .collect(),
            ok: indices
                .map(|i| pages.iter().map(|page| page.engines[i].ok).sum())
                .collect(),
            same_dom: pages.iter().filter(|page| page.same_dom).count(),
        }
    }
}

/// The results as a Markdown table, with what it says underneath.
pub fn markdown(results: &Results) -> String {
    let mut out = String::new();
    if let Some(blood) = &results.blood {
        out.push_str(&format!(
            "{} · Lightpanda {} · {blood}\n\n",
            results.stint, results.lightpanda
        ));
        out.push_str("| Page | Stint ms | Lightpanda ms | Blood ms | Matches Lightpanda | Matches Blood |\n|---|---:|---:|---:|---:|---:|\n");
        for p in &results.pages {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                p.path,
                load(&p.engines[0]),
                load(&p.engines[1]),
                load(&p.engines[2]),
                p.same_dom,
                p.same_blood.unwrap_or(false)
            ));
        }
        let t = &results.total;
        out.push_str(&format!(
            "| Total | {} | {} | {} | {} | {} |\n",
            t.median_ms[0],
            t.median_ms[1],
            t.median_ms[2],
            t.same_dom,
            t.same_blood.unwrap_or(0)
        ));
        out.push_str(&format!(
            "\nSuccessful loads {:?} of {} each. Peak RSS in MiB {:?}.\n",
            t.ok,
            results.runs * results.pages.len(),
            t.peak_rss
                .iter()
                .copied()
                .map(megabytes)
                .collect::<Vec<_>>()
        ));
        return out;
    }
    out.push_str(
        "| Page | KB | Stint ms | CPU | Lightpanda ms | CPU | Stint/LP | Stint MB | LP MB | DOM |\n",
    );
    out.push_str("|---|--:|--:|--:|--:|--:|--:|--:|--:|:-:|\n");
    for page in &results.pages {
        let (stint, lightpanda) = (&page.engines[0], &page.engines[1]);
        out.push_str(&format!(
            "| {} | {:.1} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            page.path,
            page.bytes as f64 / 1024.0,
            load(stint),
            cpu(stint.cpu_ms),
            load(lightpanda),
            cpu(lightpanda.cpu_ms),
            ratio(stint.median_ms, lightpanda.median_ms),
            megabytes(stint.peak_rss),
            megabytes(lightpanda.peak_rss),
            if page.same_dom {
                "same".to_owned()
            } else {
                "differs".to_owned()
            },
        ));
    }
    let total = &results.total;
    out.push_str(&format!(
        "| **All {} pages** | | **{:.0}** | {} | **{:.0}** | {} | **{}** | **{}** | **{}** | **{}/{}** |\n",
        results.pages.len(),
        total.median_ms[0],
        cpu(total.cpu_ms[0]),
        total.median_ms[1],
        cpu(total.cpu_ms[1]),
        ratio(total.median_ms[0], total.median_ms[1]),
        megabytes(total.peak_rss[0]),
        megabytes(total.peak_rss[1]),
        total.same_dom,
        results.pages.len(),
    ));
    let loads = results.pages.len() * results.runs;
    let speed = if total.faster_by >= 1.0 {
        format!("{:.1}x faster than", total.faster_by)
    } else {
        format!(
            "{:.1}x slower than",
            1.0 / total.faster_by.max(f64::EPSILON)
        )
    };
    let cpu = |engine: usize| total.cpu_ms[engine].map_or("-".to_owned(), |ms| ms.to_string());
    out.push_str(&format!(
        "\nStint is {speed} Lightpanda {} on the sum of medians, with {} ms of processor time against {} ms. \
         Successful process exits: Stint {}/{}, Lightpanda {}/{}. \
         Documents that were Lightpanda's, whitespace aside: {}/{} (Stint --settle and Lightpanda --wait-until settled with --wait-ms set to {} ms).\n",
        results.lightpanda,
        cpu(0),
        cpu(1),
        total.ok[0],
        loads,
        total.ok[1],
        loads,
        total.same_dom,
        results.pages.len(),
        results.settle_ms,
    ));
    out.push_str(&format!(
        "{} runs each, interleaved: the median wall time and peak resident memory of a `fetch --dump html` process, {}.\n",
        results.runs,
        results.platform,
    ));
    out
}

/// A load's time, with how many did not end well.
fn load(stats: &Stats) -> String {
    if stats.ok == stats.runs {
        stats.median_ms.to_string()
    } else {
        format!("{} ({}/{})", stats.median_ms, stats.ok, stats.runs)
    }
}

fn cpu(millis: Option<u128>) -> String {
    millis.map_or("-".to_owned(), |millis| millis.to_string())
}

/// `stint / lightpanda`, as a multiple. Below one means Stint was faster.
fn ratio(stint: u128, lightpanda: u128) -> String {
    if stint == 0 || lightpanda == 0 {
        return "-".to_owned();
    }
    format!("{:.2}x", stint as f64 / lightpanda as f64)
}

fn megabytes(bytes: Option<u64>) -> String {
    bytes.map_or("-".to_owned(), |bytes| {
        format!("{:.1}", bytes as f64 / 1_048_576.0)
    })
}

/// Whether two serialized documents are the same one, and where they part
/// if they are not. Whitespace between tags, the slash that ends an empty
/// element, and the `=""` of a boolean attribute are the serializer's
/// business, not the page's.
pub fn compare(stint: &str, lightpanda: &str) -> (bool, Option<usize>) {
    let (stint, lightpanda) = (normalized(stint), normalized(lightpanda));
    let differs_at = stint
        .bytes()
        .zip(lightpanda.bytes())
        .position(|(a, b)| a != b)
        .or((stint.len() != lightpanda.len()).then_some(stint.len().min(lightpanda.len())));
    (differs_at.is_none(), differs_at)
}

/// A document with its formatting set aside.
fn normalized(html: &str) -> String {
    let html = html.replace("=\"\"", "");
    let mut out = String::with_capacity(html.len());
    let mut space = false;
    for letter in html.chars() {
        if letter.is_whitespace() {
            space = true;
            continue;
        }
        let between_tags = letter == '<' || out.ends_with('>');
        if space && !between_tags {
            out.push(' ');
        }
        space = false;
        if letter == '>' && out.ends_with(" /") {
            out.truncate(out.len() - 2);
        }
        out.push(letter);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_does_not_tell_two_documents_apart() {
        let a = "<html>\n  <head></head><body>\n<p class=\"a\">one two</p>\n<img src=\"x\" />\n</body></html>\n";
        let b = "<html><head></head><body> <p class=\"a\">\n  one\ttwo </p><img src=\"x\">\n</body></html>";
        assert_eq!(compare(a, b), (true, None));
        // A boolean attribute, written either way.
        let input = "<input readonly=\"\" disabled>";
        assert_eq!(compare(input, "<input readonly disabled>"), (true, None));
        let other = b.replace("two", "two, then");
        let (same, at) = compare(a, &other);
        assert!(!same);
        // The same up to where the other goes on.
        let at = at.expect("where they part");
        assert!(normalized(a).is_char_boundary(at));
        assert!(normalized(a).starts_with(&normalized(&other)[..at]));
        let other = b.replace("two", "ten");
        let (same, at) = compare(a, &other);
        assert!(!same);
        assert_eq!(
            at,
            normalized(a)
                .chars()
                .zip(normalized(&other).chars())
                .position(|(x, y)| x != y)
        );
    }
}
