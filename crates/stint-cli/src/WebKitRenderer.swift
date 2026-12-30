// Native macOS snapshot helper. The Stint process owns the DOM and scripts.
import AppKit
import WebKit

struct Snapshot: Decodable {
    let html, url, format: String
    let width, height: Int
    /// Report the elements' boxes first, and wait for a `Revision`.
    let measure: Bool
    /// Show all of the page, up to this height, and not only what fits.
    let full: Int?
}

/// The document once the page has fitted itself to the boxes, if it did.
struct Revision: Decodable {
    let html: String?
}

func read<T: Decodable>(_ type: T.Type) -> T {
    guard let line = readLine(),
          let value = try? JSONDecoder().decode(type, from: Data(line.utf8))
    else { fail("Invalid input") }
    return value
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("WebKit: " + message + "\n").utf8))
    exit(1)
}

final class Renderer: NSObject, WKNavigationDelegate {
    let view: WKWebView
    let job: Snapshot
    var initial = true
    var measure: Bool
    var grown = false

    init(_ job: Snapshot) {
        self.job = job
        measure = job.measure
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        view = WKWebView(frame: NSRect(x: 0, y: 0, width: job.width, height: job.height),
                         configuration: config)
        super.init()
        view.navigationDelegate = self
    }

    func start() {
        // Keep passive remote styles, fonts and images. Restrict other
        // network activity including frames, refreshes and file access.
        let rules = #"""
        [
          {"trigger":{"url-filter":".*","resource-type":["script","media","raw","popup"]},"action":{"type":"block"}},
          {"trigger":{"url-filter":"^file:"},"action":{"type":"block"}}
        ]
        """#
        WKContentRuleListStore.default().compileContentRuleList(
            forIdentifier: "StintSnapshot", encodedContentRuleList: rules
        ) { list, error in
            guard let list = list else { fail(String(describing: error)) }
            self.view.configuration.userContentController.add(list)
            self.view.loadHTMLString(self.job.html, baseURL: URL(string: self.job.url))
        }
    }

    /// Say where each numbered element is, and take the picture of what
    /// the page makes of that.
    func reportBoxes() {
        let script = #"""
        JSON.stringify(Array.from(document.querySelectorAll('[data-stint-box]'), e => {
          const r = e.getBoundingClientRect();
          return [+e.getAttribute('data-stint-box'), ...[r.x, r.y, r.width, r.height].map(n => Math.round(n * 100) / 100)];
        }))
        """#
        view.evaluateJavaScript(script, in: nil, in: .defaultClient) { result in
            let boxes = (try? result.get()) as? String ?? "[]"
            FileHandle.standardOutput.write(Data((boxes + "\n").utf8))
            if let html = read(Revision.self).html {
                self.update(html)
            } else {
                self.capture()
            }
        }
    }

    /// Make the page the one in `html` where it stands, so that what has
    /// loaded stays. Its scripts are off, and so are transitions: they would
    /// show the change halfway. New images get a moment to load.
    func update(_ html: String) {
        let script = #"""
        const still = document.createElement('style');
        still.textContent = '*,*::before,*::after{transition:none!important}';
        const sync = (old, next) => {
          for (const {name} of [...old.attributes]) if (!next.hasAttribute(name)) old.removeAttribute(name);
          for (const {name, value} of next.attributes) if (old.getAttribute(name) !== value) old.setAttribute(name, value);
          const kids = [...old.childNodes], wanted = [...next.childNodes];
          wanted.forEach((want, i) => {
            const kid = kids[i];
            if (!kid) old.append(want);
            else if (kid.nodeName !== want.nodeName) kid.replaceWith(want);
            else if (kid.nodeType === 1) sync(kid, want);
            else if (kid.data !== want.data) kid.data = want.data;
          });
          for (const kid of kids.slice(wanted.length)) kid.remove();
        };
        sync(document.documentElement, new DOMParser().parseFromString(html, 'text/html').documentElement);
        document.head.append(still);
        const loads = [...document.images].filter(image => !image.complete && image.loading !== 'lazy')
          .map(image => new Promise(done => { image.onload = image.onerror = done; }));
        const backgrounds = new Set();
        for (const e of document.querySelectorAll('body *'))
          for (const [, , url] of getComputedStyle(e).backgroundImage.matchAll(/url\((["']?)(.*?)\1\)/g))
            if (!url.startsWith('data:')) backgrounds.add(url);
        for (const url of backgrounds)
          loads.push(new Promise(done => { const image = new Image(); image.onload = image.onerror = done; image.src = url; }));
        await Promise.race([Promise.all([...loads, document.fonts.ready]), new Promise(done => setTimeout(done, 3000))]);
        // Loaded pictures are decoded in the background before they are drawn.
        await new Promise(done => setTimeout(done, 100));
        """#
        view.callAsyncJavaScript(script, arguments: ["html": html], in: nil, in: .defaultClient) { result in
            if case .failure(let error) = result { fail(error.localizedDescription) }
            self.capture()
        }
    }

    func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let allowed = initial && action.targetFrame?.isMainFrame == true
        if allowed { initial = false }
        decisionHandler(allowed ? .allow : .cancel)
    }

    func webView(_ view: WKWebView, didFailProvisionalNavigation nav: WKNavigation!, withError error: Error) {
        fail(error.localizedDescription)
    }
    func webView(_ view: WKWebView, didFail nav: WKNavigation!, withError error: Error) {
        fail(error.localizedDescription)
    }

    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        if measure {
            measure = false
            reportBoxes()
        } else {
            capture()
        }
    }

    func capture() {
        if job.format == "pdf" {
            view.createPDF(configuration: WKPDFConfiguration()) { result in
                do { self.finish(try result.get()) } catch { fail(error.localizedDescription) }
            }
            return
        }
        if let most = job.full, !grown {
            grown = true
            grow(most)
            return
        }
        let options = WKSnapshotConfiguration()
        options.afterScreenUpdates = true
        view.takeSnapshot(with: options) { image, error in
            guard let image = image,
                  let pixels = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: self.job.width,
                      pixelsHigh: Int(self.view.bounds.height), bitsPerSample: 8, samplesPerPixel: 4,
                      hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0,
                      bitsPerPixel: 0),
                  let context = NSGraphicsContext(bitmapImageRep: pixels)
            else { fail(String(describing: error)) }
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = context
            image.draw(in: self.view.bounds)
            NSGraphicsContext.restoreGraphicsState()
            let type: NSBitmapImageRep.FileType = self.job.format == "jpeg" ? .jpeg : .png
            guard let bytes = pixels.representation(using: type, properties: [.compressionFactor: 0.92])
            else { fail("Encoding failed") }
            self.finish(bytes)
        }
    }

    /// Make the view as tall as the page, then take the picture.
    func grow(_ most: Int) {
        let script = "Math.max(document.documentElement.scrollHeight, document.body?.scrollHeight ?? 0)"
        view.evaluateJavaScript(script, in: nil, in: .defaultClient) { result in
            let tall = ((try? result.get()) as? NSNumber)?.intValue ?? 0
            let height = min(max(tall, self.job.height), most)
            self.view.setFrameSize(NSSize(width: self.job.width, height: height))
            // Pictures that come with scrolling are asked for now.
            let settled = """
            await new Promise(done => setTimeout(done, 50));
            await Promise.race([Promise.all([...document.images].filter(image => !image.complete)
              .map(image => new Promise(done => { image.onload = image.onerror = done; }))),
              new Promise(done => setTimeout(done, 3000))]);
            """
            self.view.callAsyncJavaScript(settled, in: nil, in: .defaultClient) { _ in self.capture() }
        }
    }

    func finish(_ bytes: Data) -> Never {
        FileHandle.standardOutput.write(bytes)
        exit(0)
    }
}

alarm(25)
let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let job = read(Snapshot.self)
let renderer = Renderer(job)
renderer.start()
app.run()
