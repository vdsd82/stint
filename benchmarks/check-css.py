"""Exercise CSS grid, variables, a background image and post-script state in the configured renderer."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from io import BytesIO
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory
from threading import Thread
import os
from PIL import Image

base = Path(__file__).resolve().parent

png = BytesIO()
Image.new("RGB", (4, 4), "#0066cc").save(png, "PNG")
assets = {
    "/dir/": ("text/html", b"""<!DOCTYPE html><link rel=stylesheet href='../style/grid.css'>
      <body><main><div></div><div></div></main>
      <script>document.querySelector('main').setAttribute('class','ready')</script>"""),
    "/style/grid.css": ("text/css", b"""
      :root { --ink: #cc3300 }
      body{margin:0}
      main.ready { display:grid; grid-template-columns:1fr 3fr; height:100px }
      div:first-child { background:var(--ink) }
      div:last-child { background:url(./bg.png) }"""),
    "/style/bg.png": ("image/png", png.getvalue()),
}


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path not in assets:
            self.send_error(404)
            return
        mime, data = assets[self.path]
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site, TemporaryDirectory() as tmp:
    Thread(target=site.serve_forever, daemon=True).start()
    path = Path(tmp) / "grid.png"
    run([os.environ.get("STINT", base.parent / "target/release/stint"), "screenshot",
         f"http://127.0.0.1:{site.server_port}/dir/", "-o", path], check=True, timeout=45)
    img = Image.open(path).convert("RGB")
    assert img.size == (1280, 720)
    assert img.getpixel((319, 99)) == (204, 51, 0)
    assert img.getpixel((320, 99)) == (0, 102, 204)
    assert img.getpixel((320, 100)) == (255, 255, 255)
    site.shutdown()
    print("CSS grid, external stylesheet, CSS variable and background image passed")
