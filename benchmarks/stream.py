"""Time one request at a time, separating fresh CLI launches and a warm stdin worker."""
from contextlib import nullcontext
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from statistics import median
from subprocess import PIPE, Popen, run
from threading import Thread
from time import perf_counter_ns
import json
import sys

root = Path(__file__).resolve().parent
pages = {"/"+p.name: p.read_bytes() for p in (root/"modules").iterdir() if p.is_file()}
pages["/small"] = b"<!doctype html><h1>Small page</h1>" + b"<p>listing</p>"*30


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path not in pages:
            self.send_error(404)
            return
        data = pages[self.path]
        self.send_response(200)
        self.send_header("Content-Type", "text/javascript" if self.path.endswith(".js") else "text/html")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


cmd = ["fetch", "--dump", "html", "--settle", "800"]
commands = {"stint": [root.parent/"target/release/stint", *cmd],
            "blood": [sys.argv[1], "html", "--wait-until", "settled", "--settle-ms", "800"]}
cold = '--cold-only' in sys.argv
for extra in sys.argv[2:]:
    if extra == '--cold-only':
        continue
    commands[Path(extra).name] = [extra, *cmd]
report = {}
with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    Thread(target=server.serve_forever, daemon=True).start()
    for path, marker in [("small", "<h1>Small page</h1>"), ("index.html", "<h1>Answer 42, initialized 1 time</h1>")]:
        url = f"http://127.0.0.1:{server.server_port}/{path}"
        with (nullcontext() if cold else Popen(commands["stint"] + ["--stdin", "--json"], stdin=PIPE, stdout=PIPE)) as worker:
            names = list(commands) if cold else [*commands, "stint_warm"]
            samples = {k: [] for k in names}
            for i in range(-1, 25):
                for name in names[i%len(names):]+names[:i%len(names)]:
                    start = perf_counter_ns()
                    if name == "stint_warm":
                        worker.stdin.write((url+"\n").encode())
                        worker.stdin.flush()
                        data = worker.stdout.readline()
                    else:
                        data = run(commands[name]+[url], capture_output=True, timeout=30, check=True).stdout
                    elapsed = (perf_counter_ns()-start)/1e6
                    html = json.loads(data)["html"] if name == "stint_warm" else data.decode()
                    assert marker in html, (name, html[:200])
                    if i >= 0:
                        samples[name].append(round(elapsed, 3))
            if worker:
                worker.stdin.close()
                assert worker.wait(timeout=5) == 0
            print(path, {k:median(v) for k,v in samples.items()})
            report[path] = {k:{"median_ms":median(v), "times_ms":v} for k,v in samples.items()}
    server.shutdown()
out = root/"results"/("cold.json" if cold else "stream.json")
out.parent.mkdir(exist_ok=True)
out.write_text(json.dumps(report,indent=2)+"\n")
