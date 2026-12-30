// Native macOS snapshot helper. The Stint process owns the DOM and scripts.
import AppKit
import Network
import WebKit

struct Snapshot: Decodable {
    let html, url, format: String
    let width, height: Int
    /// Report the elements' boxes first, and wait for a `Revision`.
    let measure: Bool
    /// Show all of the page, up to this height, and not only what fits.
    let full: Int?
    /// Opens up the element the page scrolls in, if all of it is to show.
    let unfold: String?
    /// Pixels to a point of the page, and how good a JPEG is, up to 1.
    let scale, quality: Double
    let dark, transparent: Bool
    /// The only element to show, or the only part of the page.
    let selector: String?
    let clip: [Double]?
    /// Whether that is where the page was scrolled to, as far as it goes.
    let scrolled: Bool
    let paper: Paper?
    /// Where images and fonts come from: anywhere, through a proxy at this
    /// port of this machine, or nowhere.
    let relay: Int?
    let offline: Bool
}

/// How a PDF is laid out, in points.
struct Paper: Decodable {
    let width, height, scale: Double
    let margin: [Double]
    let background: Bool
    let pages: [[Int?]]
    let header, footer: String?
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
    /// What a picture is of, once that is known.
    var part: NSRect?
    var window: NSWindow?
    var printed: URL?
    var unfolded = false
    /// Whether a proxy keeps what is loaded away from this machine.
    var relayed = false

    init(_ job: Snapshot) {
        self.job = job
        measure = job.measure
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        if #available(macOS 14.0, *), let port = job.relay, let port = NWEndpoint.Port(rawValue: UInt16(port)) {
            let relay = NWEndpoint.hostPort(host: "127.0.0.1", port: port)
            config.websiteDataStore.proxyConfigurations = [ProxyConfiguration(httpCONNECTProxy: relay)]
            relayed = true
        }
        if #available(macOS 13.3, *) {
            config.preferences.shouldPrintBackgrounds = job.paper?.background ?? true
        }
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        view = WKWebView(frame: NSRect(x: 0, y: 0, width: job.width, height: job.height),
                         configuration: config)
        super.init()
        view.navigationDelegate = self
        view.appearance = NSAppearance(named: job.dark ? .darkAqua : .aqua)
        if job.transparent {
            view.setValue(false, forKey: "drawsBackground")
            if #available(macOS 12.0, *) { view.underPageBackgroundColor = .clear }
        }
    }

    func start() {
        // Keep passive remote styles, fonts and images. Restrict other
        // network activity including frames, refreshes and file access.
        let rules = #"""
        [
          {"trigger":{"url-filter":".*","resource-type":["script","media","raw","popup"]},"action":{"type":"block"}},
          {"trigger":{"url-filter":"^file:"},"action":{"type":"block"}}
          MORE
        ]
        """#
        // A proxy may be passed over for this machine itself, and an older
        // macOS has none to give a page.
        let shut = job.offline || job.relay != nil && !relayed
        let more = shut ? ["^https?:"] : job.relay == nil ? [] : [
            "^https?://([^/]*@)?localhost", "^https?://([^/]*@)?[^/:]*\\\\.localhost",
            "^https?://([^/]*@)?[0-9.]+[:/]", "^https?://([^/]*@)?\\\\["]
        // The page itself is not loaded, only its parts.
        let rest = more.map { #",{"trigger":{"url-filter":""# + $0 + #"","resource-type":["image","style-sheet","font","svg-document"]},"action":{"type":"block"}}"# }
        // A store of its own: helpers that share one trip over each other.
        let folder = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        guard let store = WKContentRuleListStore(url: folder) else { fail("No room for its rules") }
        store.compileContentRuleList(
            forIdentifier: "StintSnapshot", encodedContentRuleList: rules.replacingOccurrences(of: "MORE", with: rest.joined())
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
        if let script = job.unfold, !unfolded {
            unfolded = true
            view.callAsyncJavaScript(script, arguments: [:], in: nil, in: .defaultClient) { _ in self.capture() }
            return
        }
        if let paper = job.paper, job.format == "pdf" {
            printOut(paper)
            return
        }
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
        if part == nil, job.selector != nil || job.clip != nil {
            choose()
            return
        }
        let options = WKSnapshotConfiguration()
        options.afterScreenUpdates = true
        let part = self.part ?? view.bounds
        options.rect = part
        // More of them than the screen has are drawn anew, not stretched.
        let screen = NSScreen.main?.backingScaleFactor ?? 1
        if job.scale > screen { options.snapshotWidth = NSNumber(value: part.width * job.scale / screen) }
        let size = NSSize(width: max(1, (part.width * job.scale).rounded()),
                          height: max(1, (part.height * job.scale).rounded()))
        view.takeSnapshot(with: options) { image, error in
            guard let image = image,
                  let pixels = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width),
                      pixelsHigh: Int(size.height), bitsPerSample: 8, samplesPerPixel: 4,
                      hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0,
                      bitsPerPixel: 0),
                  let context = NSGraphicsContext(bitmapImageRep: pixels)
            else { fail(String(describing: error)) }
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = context
            context.imageInterpolation = .high
            image.draw(in: NSRect(origin: .zero, size: size))
            NSGraphicsContext.restoreGraphicsState()
            let type: NSBitmapImageRep.FileType = self.job.format == "jpeg" ? .jpeg : .png
            guard let bytes = pixels.representation(using: type, properties: [.compressionFactor: self.job.quality])
            else { fail("Encoding failed") }
            self.finish(bytes)
        }
    }

    /// Find the part of the page the picture is of, and make the view hold it.
    func choose() {
        let element = "const e = document.querySelector(selector), r = e?.getBoundingClientRect(); return r ? [r.x + scrollX, r.y + scrollY, r.width, r.height] : null"
        let place = "if (scrolled) clip[1] = Math.max(0, Math.min(clip[1], Math.max(document.documentElement.scrollHeight, document.body?.scrollHeight ?? 0) - clip[3])); return clip"
        let given: [String: Any] = ["selector": job.selector ?? "", "clip": job.clip ?? [], "scrolled": job.scrolled]
        view.callAsyncJavaScript(job.selector == nil ? place : element, arguments: given, in: nil, in: .defaultClient) { result in
            guard let box = (try? result.get()) as? [NSNumber], box.count == 4 else { fail("Nothing matches the selector") }
            let (x, y) = (box[0].doubleValue, box[1].doubleValue)
            let (width, height) = (min(box[2].doubleValue, 16384), min(box[3].doubleValue, 16384))
            guard width >= 1, height >= 1, x + width > 0, y + height > 0, x + width <= 32768, y + height <= 65536
            else { fail("The part to picture is empty") }
            let part = NSRect(x: max(0, x), y: max(0, y), width: width + min(0, x), height: height + min(0, y))
            self.part = part
            // As wide as it was laid out for, unless it is wider than that.
            self.view.setFrameSize(NSSize(width: max(self.view.frame.width, part.maxX.rounded(.up)),
                                          height: max(self.view.frame.height, part.maxY.rounded(.up))))
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { self.capture() }
        }
    }

    /// Print the page to a file, as onto paper.
    func printOut(_ paper: Paper) {
        let file = FileManager.default.temporaryDirectory
            .appendingPathComponent("stint-\(UUID().uuidString).pdf")
        printed = file
        let info = NSPrintInfo(dictionary: [.jobDisposition: NSPrintInfo.JobDisposition.save, .jobSavingURL: file])
        info.paperSize = NSSize(width: paper.width, height: paper.height)
        info.topMargin = paper.margin[0]
        info.rightMargin = paper.margin[1]
        info.bottomMargin = paper.margin[2]
        info.leftMargin = paper.margin[3]
        info.scalingFactor = paper.scale
        info.isHorizontallyCentered = false
        info.isVerticallyCentered = false
        let window = NSWindow(contentRect: view.frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = view
        self.window = window
        let job = view.printOperation(with: info)
        job.showsPrintPanel = false
        job.showsProgressPanel = false
        job.view?.frame = view.bounds
        job.runModal(for: window, delegate: self,
                     didRun: #selector(didPrint(_:success:context:)), contextInfo: nil)
    }

    @objc func didPrint(_ job: NSPrintOperation, success: Bool, context: UnsafeMutableRawPointer?) {
        guard success, let file = printed, let paper = self.job.paper, let data = try? Data(contentsOf: file)
        else { fail("Printing failed") }
        try? FileManager.default.removeItem(at: file)
        finish(arrange(data, paper))
    }

    /// Keep the pages that are wanted, and write on their edges.
    func arrange(_ data: Data, _ paper: Paper) -> Data {
        if paper.pages.isEmpty, paper.header == nil, paper.footer == nil { return data }
        guard let provider = CGDataProvider(data: data as CFData), let all = CGPDFDocument(provider)
        else { fail("Printing failed") }
        let count = all.numberOfPages
        let wanted = (1...max(1, count)).filter { page in
            paper.pages.isEmpty || paper.pages.contains { page >= ($0[0] ?? 1) && page <= ($0[1] ?? count) }
        }
        guard !wanted.isEmpty else { fail("It has \(count) page\(count == 1 ? "" : "s"), and none of those") }
        let output = NSMutableData()
        var box = CGRect(x: 0, y: 0, width: paper.width, height: paper.height)
        guard let consumer = CGDataConsumer(data: output), let context = CGContext(consumer: consumer, mediaBox: &box, nil)
        else { fail("Printing failed") }
        let dates = DateFormatter()
        dates.dateFormat = "yyyy-MM-dd"
        let font = NSFont.systemFont(ofSize: 8)
        for number in wanted {
            guard let page = all.page(at: number) else { continue }
            context.beginPDFPage(nil)
            context.drawPDFPage(page)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
            for (line, room, top) in [(paper.header, paper.margin[0], true), (paper.footer, paper.margin[2], false)] {
                guard var text = line else { continue }
                for (name, value) in ["{pages}": String(count), "{page}": String(number), "{date}": dates.string(from: Date()),
                                      "{url}": job.url, "{title}": view.title ?? ""] {
                    text = text.replacingOccurrences(of: name, with: value)
                }
                let written = NSAttributedString(string: text, attributes: [.font: font, .foregroundColor: NSColor.darkGray])
                let size = written.size()
                let y = max(4, (room - size.height) / 2)
                written.draw(at: NSPoint(x: max(paper.margin[3], (paper.width - size.width) / 2),
                                         y: top ? paper.height - y - size.height : y))
            }
            NSGraphicsContext.restoreGraphicsState()
            context.endPDFPage()
        }
        context.closePDF()
        return output as Data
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
