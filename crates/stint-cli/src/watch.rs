//! `stint watch`: say what has changed on a page since it was last read.
use crate::{query, tab::Tab};
use clap::Args;
use std::{fs, io::Write, path::PathBuf, process::ExitCode, time::Duration};

#[derive(Args, Clone, Debug)]
#[group(skip)]
pub struct Watch {
    pub url: String,

    /// Remember the page in this file between runs. The first run writes it.
    #[arg(long, value_name = "FILE", required_unless_present = "every")]
    pub state: Option<PathBuf>,

    /// Go on, and read the page again after so many seconds, until stopped.
    #[arg(long, value_name = "SECS", value_parser = clap::value_parser!(u64).range(1..))]
    pub every: Option<u64>,

    /// Only what this CSS selector matches.
    #[arg(long, value_name = "CSS")]
    pub selector: Option<String>,

    /// What of the page to compare.
    #[arg(long, default_value = "text", value_parser = ["text", "markdown", "html", "links", "tables", "metadata"])]
    pub format: String,

    /// Keep running the page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 0)]
    pub settle: u64,
}

/// The lines that went and came, in order, with `-` and `+` before them.
fn changes(old: &str, new: &str) -> Vec<String> {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[same..], &new[same..]);
    let ends = old.iter().rev().zip(new.iter().rev());
    let same = ends.take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[..old.len() - same], &new[..new.len() - same]);
    let mut lines = Vec::new();
    let (mut at, mut to) = (0, 0);
    // How many lines are the same from each pair of places on.
    let wide = new.len() + 1;
    if (old.len() + 1).saturating_mul(wide) <= 16_000_000 {
        let mut kept = vec![0u32; (old.len() + 1) * wide];
        for a in (0..old.len()).rev() {
            for b in (0..new.len()).rev() {
                kept[a * wide + b] = if old[a] == new[b] {
                    kept[(a + 1) * wide + b + 1] + 1
                } else {
                    kept[(a + 1) * wide + b].max(kept[a * wide + b + 1])
                };
            }
        }
        while at < old.len() && to < new.len() {
            if old[at] == new[to] {
                (at, to) = (at + 1, to + 1);
            } else if kept[(at + 1) * wide + to] >= kept[at * wide + to + 1] {
                lines.push(format!("-{}", old[at]));
                at += 1;
            } else {
                lines.push(format!("+{}", new[to]));
                to += 1;
            }
        }
    }
    lines.extend(old[at..].iter().map(|line| format!("-{line}")));
    lines.extend(new[to..].iter().map(|line| format!("+{line}")));
    lines
}

impl Watch {
    fn read(&self, tab: &mut Tab) -> Result<String, String> {
        tab.load(&self.url)?;
        // What an error page says is no change of the page.
        if tab.status >= 400 {
            return Err(format!("The server answered with status {}", tab.status));
        }
        let read = query::read(tab, &self.format, self.selector.as_deref())?;
        // One value to a line, for the parts of a list to be told apart.
        Ok(match serde_json::from_str::<serde_json::Value>(&read) {
            Ok(serde_json::Value::Array(parts))
                if self.selector.is_some() && parts.iter().all(serde_json::Value::is_string) =>
            {
                let parts = parts.iter().filter_map(serde_json::Value::as_str);
                parts.collect::<Vec<_>>().join("\n")
            }
            Ok(value) if !matches!(self.format.as_str(), "text" | "markdown" | "html") => {
                serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
            }
            _ => read,
        })
    }

    fn remember(&self, read: &str) -> Result<(), String> {
        let Some(path) = &self.state else {
            return Ok(());
        };
        // Whole or not at all.
        let mut new = path.clone().into_os_string();
        new.push(".new");
        fs::write(&new, read)
            .and_then(|()| fs::rename(&new, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn run(&self) -> ExitCode {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime for the network");
        let mut before = None;
        if let Some(path) = &self.state {
            match fs::read_to_string(path) {
                Ok(text) => before = Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    eprintln!("stint: {}: {e}", path.display());
                    return ExitCode::from(2);
                }
            }
        }
        let mut tab = Tab::new(runtime.handle(), Default::default());
        tab.settle = Duration::from_millis(self.settle);
        loop {
            let mut changed = false;
            let read = self.read(&mut tab).and_then(|read| {
                match &before {
                    None => eprintln!("stint: {} read for the first time", self.url),
                    Some(old) => {
                        let lines = changes(old, &read);
                        changed = !lines.is_empty();
                        let mut out = std::io::stdout().lock();
                        for line in lines {
                            writeln!(out, "{line}").map_err(|e| e.to_string())?;
                        }
                        out.flush().map_err(|e| e.to_string())?;
                    }
                }
                self.remember(&read)?;
                before = Some(read);
                Ok(())
            });
            if let Err(error) = &read {
                eprintln!("stint: {error}");
            }
            let Some(every) = self.every else {
                return match (read, changed) {
                    (Err(_), _) => ExitCode::from(2),
                    (_, true) => ExitCode::from(1),
                    _ => ExitCode::SUCCESS,
                };
            };
            std::thread::sleep(Duration::from_secs(every));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::changes;

    #[test]
    fn what_changed_is_told_line_by_line() {
        assert!(changes("a\nb\nc", "a\nb\nc").is_empty());
        assert_eq!(changes("a\nb\nc\nd", "a\nB\nc\nd"), ["-b", "+B"]);
        assert_eq!(changes("a\nc", "a\nb\nc\nd"), ["+b", "+d"]);
        assert_eq!(changes("", "a"), ["+a"]);
        assert_eq!(changes("a", ""), ["-a"]);
    }
}
