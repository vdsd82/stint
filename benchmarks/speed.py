"""Time Stint, Lightpanda, Blood and headless Chrome on the same local pages
and draw assets/speed.svg.

Run `cargo build --release -p stint-cli -p stint-bench` and `stint-bench`
first, which downloads Lightpanda and its demo site. Then, from the root:

    npm ci --prefix benchmarks --ignore-scripts
    python3 benchmarks/speed.py
"""

import argparse
import functools
import json
import os
import platform
import statistics
import subprocess
import tempfile
import threading
import time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BENCH = ROOT / "benchmarks"
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
BLOOD = BENCH / "node_modules/@context-dot-dev/blood-browser-darwin-arm64/bin/blood-browser"
RUNS = 3


class Quiet(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


class Server(ThreadingHTTPServer):
    # An engine that has what it wants may hang up on a request.
    def handle_error(self, request, address):
        pass


def engines(profile):
    stint = str(ROOT / "target/release/stint")
    lightpanda = str(BENCH / ".cache/lightpanda/1.0.11/lightpanda")
    return {
        "Stint": lambda url: [stint, "fetch", "--dump", "html", "--settle", "800", url],
        "Lightpanda": lambda url: [lightpanda, "fetch", "--dump", "html",
                                   "--wait-until", "settled", "--wait-ms", "800", url],
        "Blood": lambda url: [str(BLOOD), "html", url,
                              "--wait-until", "settled", "--settle-ms", "800"],
        "Headless Chrome": lambda url: [CHROME, "--headless=new", "--dump-dom",
                                        "--disable-gpu", "--no-first-run",
                                        "--disable-background-networking",
                                        "--disable-component-update",
                                        f"--user-data-dir={profile}", url],
    }


def load(command):
    start = time.perf_counter()
    done = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=60,
                          env={**os.environ, "LIGHTPANDA_DISABLE_TELEMETRY": "true"})
    elapsed = (time.perf_counter() - start) * 1000
    return elapsed, done.returncode == 0 and len(done.stdout) > 0


def measure(previous=None, runs=RUNS):
    def commands(profile):
        options = engines(profile)
        if previous is None:
            return options
        current = options["Stint"]
        return {"Stint": current, "Previous": lambda url: [str(previous), *current(url)[1:]]}

    paths = [p["path"] for p in json.loads((BENCH / "results/latest.json").read_text())["pages"]]
    handler = functools.partial(Quiet, directory=str(BENCH / ".cache/demo/demo-main/public"))
    server = Server(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    times, failed = {}, {}
    with tempfile.TemporaryDirectory() as temp:
        names = list(commands(temp))
        for i, path in enumerate(paths):
            samples = {name: [] for name in names}
            # One warmup, then the order rotates so no engine always goes first.
            for run in range(runs + 1):
                for name in names[(i + run) % len(names):] + names[:(i + run) % len(names)]:
                    profile = tempfile.mkdtemp(dir=temp)
                    elapsed, ok = load(commands(profile)[name](base + path))
                    if run:
                        samples[name].append(elapsed)
                        failed[name] = failed.get(name, 0) + (not ok)
            for name in names:
                times.setdefault(name, []).append(statistics.median(samples[name]))
    server.shutdown()
    return {
        "platform": f"{platform.system()} {platform.machine()}",
        "pages": len(paths),
        "runs": runs,
        "total_ms": {name: round(sum(values)) for name, values in times.items()},
        "median_page_ms": {name: round(statistics.median(values), 1) for name, values in times.items()},
        "failed_runs": failed,
    }


def draw(result):
    rows = sorted(result["total_ms"].items(), key=lambda row: row[1])
    longest = rows[-1][1]
    left, span, top, step = 160, 520, 96, 44
    height = top + step * len(rows) + 46
    font = "font-family='-apple-system,BlinkMacSystemFont,Segoe UI,Helvetica,Arial,sans-serif'"
    out = [
        f"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 800 {height}' width='800' height='{height}' {font} role='img'>",
        "<title>Time to load the pages, by engine</title>",
        f"<rect width='800' height='{height}' rx='10' fill='#fcfcfb' stroke='#e4e3df'/>",
        f"<text x='24' y='36' font-size='19' font-weight='600' fill='#0b0b0b'>Time to load {result['pages']} pages, by headless engine</text>",
        "<text x='24' y='60' font-size='13' fill='#52514e'>Total of median times, program launch to exit. Shorter is faster.</text>",
        f"<line x1='{left}' y1='{top - 12}' x2='{left}' y2='{top + step * len(rows) - 8}' stroke='#c3c2b7'/>",
    ]
    for n, (name, total) in enumerate(rows):
        y = top + n * step
        width = max(8, span * total / longest)
        fill = "#2a78d6" if name == "Stint" else "#b5b4ad"
        label = f"{total / 1000:.2f} s"
        if name != "Stint":
            label += f" · {total / result['total_ms']['Stint']:.1f}× Stint"
        weight = "600" if name == "Stint" else "400"
        out.append(f"<text x='{left - 12}' y='{y + 15}' font-size='14' font-weight='{weight}' text-anchor='end' fill='#0b0b0b'>{name}</text>")
        out.append(f"<path d='M{left} {y}h{width - 4:.1f}q4 0 4 4v14q0 4 -4 4h-{width - 4:.1f}z' fill='{fill}'/>")
        # A bar that nearly fills the chart carries its label inside.
        if width > span * 0.75:
            out.append(f"<text x='{left + width - 10:.1f}' y='{y + 16}' font-size='13' text-anchor='end' fill='#0b0b0b'>{label}</text>")
        else:
            out.append(f"<text x='{left + width + 10:.1f}' y='{y + 16}' font-size='13' fill='#0b0b0b'>{label}</text>")
    out.append(f"<text x='24' y='{height - 18}' font-size='11' fill='#6b6a66'>Lightpanda demo site served from the same Mac ({result['platform']}), {result['runs']} runs a page. Network time is not included.</text>")
    out.append("</svg>")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compare", type=Path, help="Compare only with this previous Stint binary, leaving the chart unchanged")
    args = parser.parse_args()
    if args.compare:
        result = measure(args.compare.resolve(strict=True), runs=9)
        print(json.dumps(result, indent=2))
        raise SystemExit(int(any(result["failed_runs"].values())))
    result = measure()
    (BENCH / "results/speed.json").write_text(json.dumps(result, indent=2) + "\n")
    (ROOT / "assets/speed.svg").write_text(draw(result))
    print(json.dumps(result, indent=2))
