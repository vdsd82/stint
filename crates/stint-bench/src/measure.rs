//! Timing one load by one engine, as a user would run it: a process, a URL,
//! and the clock.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A browser to measure.
#[derive(Clone)]
pub struct Engine {
    pub name: &'static str,
    pub binary: PathBuf,
}

/// One load: how long it took, how much memory it peaked at, whether it
/// ended well, and what it printed.
#[derive(Clone, Debug)]
pub struct Sample {
    pub millis: u128,
    /// Processor time, the system's share included.
    pub cpu_ms: Option<u128>,
    /// The largest resident set the process reached, in bytes.
    pub peak_rss: Option<u64>,
    pub ok: bool,
    /// The document it printed.
    pub html: String,
}

/// `/usr/bin/time`, where it says how to ask for memory. `None` without it.
fn time_tool() -> Option<(PathBuf, &'static str)> {
    let path = Path::new("/usr/bin/time");
    if !path.is_file() {
        return None;
    }
    let flag = match std::env::consts::OS {
        "macos" => "-l",
        _ => "-v",
    };
    Some((path.to_path_buf(), flag))
}

/// Load `url` with `engine`, printing the document as HTML, with `extra`
/// arguments after the URL.
pub fn load(engine: &Engine, url: &str, extra: &[&str], timeout: Duration) -> Sample {
    // `time` runs the engine, and reports what it used.
    let timed = time_tool();
    let mut command = match &timed {
        Some((time, flag)) => {
            let mut command = Command::new(time);
            command.arg(flag).arg(&engine.binary);
            command
        }
        None => Command::new(&engine.binary),
    };
    if engine.name == "blood" {
        command.args(["html", url]);
    } else {
        command.args(["fetch", "--dump", "html", url]);
    }
    command
        .args(extra)
        .env("LIGHTPANDA_DISABLE_TELEMETRY", "true");
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let started = Instant::now();
    let Ok(mut child) = command.spawn() else {
        return Sample {
            millis: 0,
            cpu_ms: None,
            peak_rss: None,
            ok: false,
            html: String::new(),
        };
    };
    // Both pipes are drained as they fill, or a long dump would wait on us.
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let mut killed = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_micros(500));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                killed = true;
                break None;
            }
        }
    };
    let millis = started.elapsed().as_millis();
    let output = stdout.join().unwrap_or_default();
    let reported = String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned();
    let used = if killed {
        Used::default()
    } else {
        used(&reported)
    };
    Sample {
        millis,
        cpu_ms: used.cpu_ms,
        peak_rss: used.peak_rss,
        ok: !killed && !output.is_empty() && status.is_some_and(|status| status.success()),
        html: String::from_utf8_lossy(&output).into_owned(),
    }
}

/// Read a pipe to its end on its own thread.
fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    })
}

/// What `time` said a process used.
#[derive(Default)]
struct Used {
    cpu_ms: Option<u128>,
    peak_rss: Option<u64>,
}

/// Read `time`'s report. BSD lists `value label` pairs; GNU lists
/// `label: value` lines.
fn used(reported: &str) -> Used {
    let mut used = Used::default();
    let mut cpu = 0.0;
    let mut measured = false;
    for line in reported.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for (value, label) in words
            .chunks(2)
            .filter_map(|pair| Some((pair[0], *pair.get(1)?)))
        {
            match label {
                "user" | "sys" => {
                    if let Ok(seconds) = value.parse::<f64>() {
                        cpu += seconds;
                        measured = true;
                    }
                }
                "maximum" => used.peak_rss = value.parse().ok(),
                _ => {}
            }
        }
        if let Some((label, value)) = line.rsplit_once(':') {
            match label.trim() {
                "User time (seconds)" | "System time (seconds)" => {
                    if let Ok(seconds) = value.trim().parse::<f64>() {
                        cpu += seconds;
                        measured = true;
                    };
                }
                "Maximum resident set size (kbytes)" => {
                    used.peak_rss = value.trim().parse::<u64>().ok().map(|kb| kb * 1024);
                }
                _ => {}
            }
        }
    }
    used.cpu_ms = measured.then_some((cpu * 1000.0).round() as u128);
    used
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bsd_and_gnu_reports_are_read() {
        assert_eq!(used("0.01 real 0.00 user 0.00 sys").cpu_ms, Some(0));
        assert_eq!(used("").cpu_ms, None);
        let bsd = "        0.76 real         0.02 user         0.01 sys\n            28459008  maximum resident set size\n                   0  average shared memory size\n";
        let bsd = used(bsd);
        assert_eq!(bsd.cpu_ms, Some(30));
        assert_eq!(bsd.peak_rss, Some(28_459_008));

        let gnu = "\tCommand being timed: \"lightpanda\"\n\tUser time (seconds): 0.02\n\tSystem time (seconds): 0.01\n\tMaximum resident set size (kbytes): 28459008\n\tExit status: 0\n";
        let gnu = used(gnu);
        assert_eq!(gnu.cpu_ms, Some(30));
        assert_eq!(gnu.peak_rss, Some(28_459_008 * 1024));
    }
}
