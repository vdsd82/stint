"""Compare one-shot and pooled CLI reads of twenty distinct local HTML pages."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from statistics import median
from subprocess import run
from threading import Thread
from time import perf_counter_ns
import json
import sys


class Pages(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path not in fixtures:
            self.send_error(404)
            return
        data = fixtures[self.path]
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


fixtures = {}
for i in range(20):
    items = "".join(f"<li>Listing {j}</li>" for j in range(4 + i * 4))
    fixtures[f"/{i}"] = (
        f"<!DOCTYPE html><html><head><title>Catalog {i}</title></head>"
        f"<body><h1>Page {i}</h1><ul>{items}</ul></body></html>"
    ).encode()

root = Path(__file__).resolve().parent
stint = str(root.parent / "target/release/stint")
blood = sys.argv[1]
report = {}
with ThreadingHTTPServer(("127.0.0.1", 0), Pages) as server:
    Thread(target=server.serve_forever, daemon=True).start()
    urls = [f"http://127.0.0.1:{server.server_port}{p}" for p in fixtures]
    for batch in [False, True]:
        commands = {
            "stint": [stint, "fetch", "--dump", "html", "--settle", "800"],
            "blood": [blood, "html", "--wait-until", "settled", "--settle-ms", "800"],
        }
        if batch:
            commands["stint"].append("--json")
            commands["blood_serial"] = commands["blood"] + ["--concurrency", "1"]
        names = list(commands)
        samples = {name: [] for name in names}
        for i in range(-1, 20):
            for j in range(len(names)):
                name = names[(i+j) % len(names)]
                pages = urls if batch else [urls[i]]
                start = perf_counter_ns()
                child = run(commands[name]+pages, capture_output=True, timeout=30, check=True)
                elapsed = (perf_counter_ns()-start)/1e6
                lines = child.stdout.decode().splitlines() if batch else [child.stdout.decode()]
                assert len(lines) == len(pages), (name, lines[:1])
                for line, url in zip(lines, pages):
                    n = int(url.split("/")[-1])
                    assert f"<h1>Page {n}</h1>" in line and f"Listing {3+n*4}</li>" in line, line[:300]
                if i >= 0:
                    samples[name].append(round(elapsed, 3))
        key = "batch_20" if batch else "single"
        report[key] = {k: {"median_ms":median(v), "times_ms":v} for k,v in samples.items()}
        print(key, {k:round(median(v),3) for k,v in samples.items()})
    server.shutdown()
out = root / "results/small-pages.json"
out.parent.mkdir(exist_ok=True)
out.write_text(json.dumps(report,indent=2)+"\n")
