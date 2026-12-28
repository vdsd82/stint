"""Verify the expected module output before comparing fetch times."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from subprocess import run
from threading import Thread
import os
import sys

base = Path(__file__).resolve().parent
handler = partial(SimpleHTTPRequestHandler, directory=str(base / "modules"))
with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
    thread = Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url = f"http://127.0.0.1:{server.server_port}/"
    os.environ["LIGHTPANDA_DISABLE_TELEMETRY"] = "true"
    commands = {
        "Stint": [base.parent / "target/release/stint", "fetch", "--dump", "html",
                  url, "--settle", "800"],
        "Lightpanda": [base / ".cache/lightpanda/1.0.11/lightpanda", "fetch",
                       "--dump", "html", url, "--wait-until", "settled", "--wait-ms", "800"],
        "Blood": [sys.argv[1], "html", url, "--wait-until", "settled", "--settle-ms", "800"],
    }
    results = {}
    for name, command in commands.items():
        child = run(command, capture_output=True, timeout=30)
        results[name] = child.returncode == 0 and b"<h1>Answer 42, initialized 1 time</h1>" in child.stdout
        print(name, "pass" if results[name] else "missing expected result", child.stdout[:220])
    server.shutdown()
    thread.join()
    if not results["Stint"]:
        sys.exit(1)
