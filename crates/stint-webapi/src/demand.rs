//! What is made only when a script asks for it. A realm has a name for
//! each, on the global object or on a prototype, and nothing behind it: the
//! bundled script that makes it is run the first time one is used. Most
//! pages use none, and setting a page up has to be quick.
//!
//! A script answers with an object: its classes by name, its methods by
//! name, and what reads and writes an attribute as `get name` and
//! `set name`. `capabilities.js` says which script that is for a group.

use v8::{FunctionTemplate, Local, PinScope, PropertyAttribute, ReturnValue, Value};

use crate::builder::Templates;
use crate::interop::{self, Args, PropArgs, Rv};
use crate::world::Interface;

/// What a window and a worker both have: a group, then its globals.
const EVERYWHERE: [(&str, &str); 8] = [
    (
        "platform",
        "TextEncoder TextDecoder TextEncoderStream TextDecoderStream ReadableStream WritableStream \
         TransformStream AbortController AbortSignal MessageChannel MessagePort BroadcastChannel \
         structuredClone reportError Blob File FileReader FileList DataTransfer FormData WebSocket \
         ErrorEvent PromiseRejectionEvent MessageEvent ProgressEvent CloseEvent FocusEvent InputEvent \
         CompositionEvent TouchEvent PointerEvent WheelEvent DragEvent CountQueuingStrategy \
         ByteLengthQueuingStrategy",
    ),
    (
        "database",
        "indexedDB IDBCursor IDBCursorWithValue IDBFactory IDBDatabase IDBTransaction IDBObjectStore \
         IDBIndex IDBRequest IDBOpenDBRequest IDBKeyRange IDBVersionChangeEvent",
    ),
    ("subtle", "SubtleCrypto CryptoKey"),
    ("compression", "CompressionStream DecompressionStream"),
    (
        "timing",
        "Performance PerformanceEntry PerformanceMark PerformanceMeasure PerformanceObserver \
         PerformanceObserverEntryList PerformanceResourceTiming",
    ),
    (
        "geometry",
        "DOMPoint DOMPointReadOnly DOMMatrix DOMMatrixReadOnly DOMRectReadOnly DOMQuad",
    ),
    ("extras", "EventSource URLPattern"),
    (
        "canvas",
        "CanvasGradient CanvasPattern ImageBitmap ImageData OffscreenCanvas \
         OffscreenCanvasRenderingContext2D Path2D TextMetrics createImageBitmap",
    ),
];

/// What only a window has, and few pages name. These are not properties
/// until they are asked for: the window answers to them when nothing else
/// is called so.
const RARE: [(&str, &str); 15] = [
    (
        "element",
        "HTMLAnchorElement HTMLAreaElement HTMLAudioElement HTMLBRElement HTMLBaseElement \
         HTMLBodyElement HTMLButtonElement HTMLCanvasElement HTMLDListElement HTMLDataElement \
         HTMLDataListElement HTMLDetailsElement HTMLDialogElement HTMLDirectoryElement HTMLDivElement \
         HTMLEmbedElement HTMLFieldSetElement HTMLFontElement HTMLFormElement HTMLFrameElement \
         HTMLFrameSetElement HTMLHRElement HTMLHeadElement HTMLHeadingElement HTMLHtmlElement \
         HTMLIFrameElement HTMLImageElement HTMLInputElement HTMLLIElement HTMLLabelElement \
         HTMLLegendElement HTMLLinkElement HTMLMapElement HTMLMarqueeElement HTMLMediaElement \
         HTMLMenuElement HTMLMetaElement HTMLMeterElement HTMLModElement HTMLOListElement \
         HTMLObjectElement HTMLOptGroupElement HTMLOptionElement HTMLOutputElement HTMLParagraphElement \
         HTMLParamElement HTMLPictureElement HTMLPreElement HTMLProgressElement HTMLQuoteElement \
         HTMLScriptElement HTMLSelectElement HTMLSlotElement HTMLSourceElement HTMLSpanElement \
         HTMLStyleElement HTMLTableCaptionElement HTMLTableCellElement HTMLTableColElement \
         HTMLTableElement HTMLTableRowElement HTMLTableSectionElement HTMLTemplateElement \
         HTMLTextAreaElement HTMLTimeElement HTMLTitleElement HTMLTrackElement HTMLUListElement \
         HTMLVideoElement",
    ),
    (
        "svg",
        "SVGElement SVGGraphicsElement SVGGeometryElement SVGAElement SVGCircleElement \
         SVGClipPathElement SVGDefsElement SVGDescElement SVGEllipseElement SVGFilterElement \
         SVGForeignObjectElement SVGGElement SVGImageElement SVGLineElement SVGLinearGradientElement \
         SVGMarkerElement SVGMaskElement SVGPathElement SVGPatternElement SVGPolygonElement \
         SVGPolylineElement SVGRadialGradientElement SVGRectElement SVGSVGElement SVGScriptElement \
         SVGStopElement SVGStyleElement SVGSwitchElement SVGSymbolElement SVGTSpanElement \
         SVGTextElement SVGTextPathElement SVGTitleElement SVGUseElement SVGViewElement",
    ),
    (
        "webgl",
        "WebGLRenderingContext WebGLProgram WebGLShader WebGLBuffer WebGLUniformLocation",
    ),
    (
        "lists",
        "HTMLFormControlsCollection HTMLOptionsCollection RadioNodeList XMLDocument CDATASection \
         IntersectionObserverEntry ResizeObserverEntry ResizeObserverSize PluginArray MimeTypeArray \
         Plugin MimeType",
    ),
    (
        "rules",
        "CSSRule CSSRuleList CSSStyleRule CSSGroupingRule CSSConditionRule CSSMediaRule \
         CSSSupportsRule CSSImportRule CSSFontFaceRule CSSKeyframesRule CSSKeyframeRule \
         CSSLayerBlockRule CSSContainerRule CSSPageRule CSSNamespaceRule MediaList StyleSheet",
    ),
    ("geometry", "WebKitCSSMatrix"),
    (
        "platform",
        "ResizeObserver Worker Image Option PopStateEvent HashChangeEvent PageTransitionEvent \
         StorageEvent SubmitEvent AnimationEvent TransitionEvent ClipboardEvent ToggleEvent \
         FormDataEvent MediaQueryListEvent BeforeUnloadEvent",
    ),
    ("media", "MediaQueryList FontFace FontFaceSet"),
    ("animation", "Animation"),
    ("canvas", "CanvasRenderingContext2D"),
    (
        "ranges",
        "Range StaticRange AbstractRange Selection NodeIterator TreeWalker",
    ),
    (
        "timing",
        "PerformanceNavigationTiming PerformanceTiming PerformanceNavigation",
    ),
    ("xpath", "XPathResult XPathEvaluator XPathExpression"),
    (
        "page",
        "Audio scheduler visualViewport XMLSerializer ShadowRoot",
    ),
    (
        "extras",
        "cookieStore CookieStore CookieChangeEvent ElementInternals CustomStateSet TimeRanges \
         MediaError Touch TouchList Permissions PermissionStatus Clipboard ClipboardItem \
         StorageManager LockManager Lock Geolocation GeolocationPosition GeolocationPositionError \
         GeolocationCoordinates ScreenOrientation VisualViewport",
    ),
];

/// The members of prototypes made so: an interface, a group, then the
/// members. A method ends in `()`, and what cannot be written in `!`.
const MEMBERS: [(Interface, &str, &str); 7] = [
    (
        Interface::Document,
        "ranges",
        "createRange() createNodeIterator() createTreeWalker() getSelection()",
    ),
    (
        Interface::Document,
        "xpath",
        "evaluate() createExpression() createNSResolver()",
    ),
    (
        Interface::Document,
        "extras",
        "fullscreenEnabled! exitFullscreen() \
         pictureInPictureEnabled! exitPictureInPicture() exitPointerLock() \
         queryCommandEnabled() queryCommandState() queryCommandIndeterm() \
         queryCommandValue() designMode applets! alinkColor bgColor \
         fgColor linkColor vlinkColor createCDATASection() clear() \
         captureEvents() releaseEvents() hasStorageAccess() requestStorageAccess() \
         startViewTransition() wasDiscarded! prerendering!",
    ),
    (
        Interface::Element,
        "extras",
        "part requestFullscreen() requestPointerLock() setPointerCapture() releasePointerCapture() \
         hasPointerCapture() scrollIntoViewIfNeeded() moveBefore() currentCSSZoom!",
    ),
    (
        Interface::HtmlElement,
        "extras",
        "popover showPopover() hidePopover() togglePopover() popoverTargetElement \
         popoverTargetAction attachInternals() writingSuggestions virtualKeyboardPolicy",
    ),
    (Interface::Document, "extras", "moveBefore()"),
    (Interface::DocumentFragment, "extras", "moveBefore()"),
];

fn entries(
    table: &'static [(&'static str, &'static str)],
) -> impl Iterator<Item = (&'static str, &'static str)> {
    table
        .iter()
        .flat_map(|(group, names)| names.split_ascii_whitespace().map(|name| (*group, name)))
}

/// The members made so, by the interface they are on.
pub fn members() -> impl Iterator<Item = (Interface, &'static str)> {
    MEMBERS.iter().flat_map(|(interface, _, names)| {
        names
            .split_ascii_whitespace()
            .map(|name| (*interface, name.trim_end_matches(['(', ')', '!'])))
    })
}

/// Put the names on the templates, before any of them is a function.
pub(crate) fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    let window = templates.instance(scope, Interface::Window);
    let worker = templates.instance(scope, Interface::DedicatedWorkerGlobalScope);
    // Those of a page's user interface are the window's alone.
    let page_only = |name: &str| {
        matches!(
            name,
            "FocusEvent"
                | "InputEvent"
                | "CompositionEvent"
                | "TouchEvent"
                | "PointerEvent"
                | "WheelEvent"
                | "DragEvent"
        )
    };
    for (_, name) in entries(&EVERYWHERE) {
        global(scope, window, name);
        if !page_only(name) {
            global(scope, worker, name);
        }
    }
    for (index, (interface, _, names)) in MEMBERS.iter().enumerate() {
        let prototype = templates.prototype(scope, *interface);
        for name in names.split_ascii_whitespace() {
            member(scope, prototype, index as u32, name);
        }
    }
}

fn global(scope: &PinScope<'_, '_, ()>, instance: Local<'_, v8::ObjectTemplate>, name: &str) {
    instance.set_accessor_with_configuration(
        interop::name(scope, name),
        v8::AccessorConfiguration::new(interop::read(global_get))
            .setter(interop::written(global_set))
            .property_attribute(PropertyAttribute::DONT_ENUM),
    );
}

/// The names that are not properties yet, for whoever lists the window's.
pub(crate) fn rare() -> impl Iterator<Item = &'static str> {
    entries(&RARE).map(|(_, name)| name)
}

/// Whether it is one of them.
pub(crate) fn is_rare(name: &str) -> bool {
    group_of(name).is_some_and(|group| RARE.iter().any(|(rare, _)| *rare == group))
}

/// The group a global is of.
fn group_of(name: &str) -> Option<&'static str> {
    static GROUPS: std::sync::OnceLock<std::collections::HashMap<&str, &str>> =
        std::sync::OnceLock::new();
    GROUPS
        .get_or_init(|| {
            entries(&EVERYWHERE)
                .chain(entries(&RARE))
                .map(|(group, name)| (name, group))
                .collect()
        })
        .get(name)
        .copied()
}

/// Have a script make one of its own.
fn make<'s>(scope: &mut PinScope<'s, '_>, group: &str, name: &str) -> Option<Local<'s, Value>> {
    let hook = crate::hooks::hook(scope, "make")?;
    let args = [interop::string(scope, group), interop::string(scope, name)];
    hook.call(scope, interop::undefined(scope), &args)
}

/// Make a global, which is an ordinary property from then on.
pub(crate) fn global_of<'s>(scope: &mut PinScope<'s, '_>, name: &str) -> Option<Local<'s, Value>> {
    let made = make(scope, group_of(name)?, name)?;
    put(scope, name, made);
    Some(made)
}

fn global_get<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    _args: PropArgs<'a>,
    mut rv: ReturnValue<'r, Value>,
) {
    let name = name.to_rust_string_lossy(scope);
    if let Some(made) = global_of(scope, &name) {
        rv.set(made);
    }
}

/// A page may put its own there.
fn global_set<'s, 'i, 'a>(
    scope: &mut PinScope<'s, 'i>,
    name: Local<'a, v8::Name>,
    value: Local<'a, Value>,
    _args: PropArgs<'a>,
    _rv: ReturnValue<()>,
) {
    let name = name.to_rust_string_lossy(scope);
    let value = Local::new(scope, value);
    put(scope, &name, value);
}

fn put(scope: &mut PinScope<'_, '_>, name: &str, value: Local<'_, Value>) {
    let global = interop::window(scope);
    let name = interop::name(scope, name);
    // Written over, the accessor would be asked to write it, and the window
    // asked what it already has of that name.
    let names = interop::world(scope).names_elements.replace(false);
    let _ = global.delete(scope, name.into());
    let _ = global.define_own_property(scope, name, value, PropertyAttribute::DONT_ENUM);
    interop::world(scope).names_elements.set(names);
}

/// A function that has a script do its work.
fn forward<'s>(
    scope: &PinScope<'s, '_, ()>,
    at: u32,
    called: &str,
    length: i32,
) -> Local<'s, FunctionTemplate> {
    let data = interop::text(scope, &format!("{at} {called}"));
    let function = FunctionTemplate::builder(interop::called(run))
        .data(data.cast())
        .length(length)
        .build(scope);
    function.set_class_name(interop::text(scope, called));
    function
}

fn member(
    scope: &PinScope<'_, '_, ()>,
    prototype: Local<'_, v8::ObjectTemplate>,
    at: u32,
    name: &str,
) {
    if let Some(name) = name.strip_suffix("()") {
        let function = forward(scope, at, name, 0);
        prototype.set(interop::name(scope, name), function.cast());
        return;
    }
    let fixed = name.ends_with('!');
    let name = name.trim_end_matches('!');
    let get = forward(scope, at, &format!("get {name}"), 0);
    let set = (!fixed).then(|| forward(scope, at, &format!("set {name}"), 1));
    prototype.set_accessor_property(
        interop::name(scope, name),
        Some(get),
        set,
        PropertyAttribute::NONE,
    );
}

fn run<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let asked = args.data().to_rust_string_lossy(scope);
    let Some((at, name)) = asked.split_once(' ') else {
        return;
    };
    let Some((_, group, _)) = at.parse().ok().and_then(|at: usize| MEMBERS.get(at)) else {
        return;
    };
    let Some(function) = make(scope, group, name) else {
        return;
    };
    let Ok(function) = function.try_cast::<v8::Function>() else {
        interop::illegal(scope);
        return;
    };
    let passed: Vec<_> = (0..args.length()).map(|index| args.get(index)).collect();
    // What it throws is the answer.
    if let Some(value) = function.call(scope, args.this().cast(), &passed) {
        rv.set(value);
    }
}
