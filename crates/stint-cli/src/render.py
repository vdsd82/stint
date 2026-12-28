"""Optional static DOM renderer. All scripts have already run in Stint."""
import base64
import io
import sys
import signal

if hasattr(signal, "alarm"):
    signal.alarm(20)
from weasyprint import CSS, HTML
from weasyprint.urls import URLFetcher

kind, encoding, width, height = sys.argv[1:]
screen = kind != "pdf"
fetcher = URLFetcher(allowed_protocols={"data"}, allow_redirects=False)
html = HTML(string=sys.stdin.buffer.read().decode(), url_fetcher=fetcher,
            media_type="screen" if screen else "print")
styles = []
if screen:
    rule = f"@page {{size: {int(width)}px {int(height)}px !important; margin: 0 !important}}"
    styles.append(CSS(string=rule, url_fetcher=fetcher))
data = html.write_pdf(stylesheets=styles)
if screen:
    import pypdfium2
    with pypdfium2.PdfDocument(data) as doc:
        image = doc[0].render(scale=96/72).to_pil()
        buf = io.BytesIO()
        image.save(buf, format=kind.upper())
        data = buf.getvalue()
sys.stdout.buffer.write(base64.b64encode(data) if encoding == "base64" else data)
