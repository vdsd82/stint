//! Test pages shared by the engine's integration tests. Each page exercises
//! one behaviour, and says so in its name.

/// A script that changes an element's text while parsing is under way.
pub const INLINE_SCRIPT: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script>document.getElementById('target').textContent = 'after';</script>
</body></html>"#;

/// Parser-blocking scripts run in order, and each one sees only the markup
/// parsed before it.
pub const PARSER_BLOCKING: &str = r#"<!doctype html>
<html><body><div id="log"></div>
<script>document.getElementById('log').textContent += 'first,';</script>
<p>between</p>
<script>
  document.getElementById('log').textContent +=
    document.getElementById('late') ? 'saw-late,' : 'not-yet,';
</script>
<p id="late">late</p>
<script>document.getElementById('log').textContent += 'saw-late';</script>
</body></html>"#;

/// The page's behaviour lives in an external script.
pub const EXTERNAL_SCRIPT: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script src="/scripts/external.js"></script>
</body></html>"#;

/// Two external scripts, to check they run one after the other.
pub const TWO_EXTERNAL_SCRIPTS: &str = r#"<!doctype html>
<html><body><div id="log"></div>
<script src="/scripts/first.js"></script>
<script src="/scripts/second.js"></script>
</body></html>"#;

/// The script in the page loads a second script by inserting a tag.
pub const DYNAMIC_SCRIPT: &str = r#"<!doctype html>
<html><body><div id="log">start</div>
<script>
  const s = document.createElement('script');
  s.src = '/scripts/dynamic.js';
  document.body.appendChild(s);
</script>
</body></html>"#;

/// The DOM changes from a timer callback.
pub const TIMER: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script>setTimeout(() => { document.getElementById('target').textContent = 'timer'; }, 20);</script>
</body></html>"#;

/// The DOM changes from a promise callback.
pub const MICROTASK: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script>Promise.resolve().then(() => { document.getElementById('target').textContent = 'microtask'; });</script>
</body></html>"#;

/// A timer chains into another timer.
pub const TIMER_CHAIN: &str = r#"<!doctype html>
<html><body><div id="log"></div>
<script>
  const log = document.getElementById('log');
  setTimeout(() => { log.textContent += 'one,'; setTimeout(() => { log.textContent += 'two'; }, 10); }, 10);
</script>
</body></html>"#;

/// A failing script must not stop the scripts after it.
pub const RECOVERS_FROM_THROW: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script>throw new Error('boom');</script>
<script>document.getElementById('target').textContent = 'second ran';</script>
</body></html>"#;

/// A script that never returns, for termination tests.
pub const INFINITE_LOOP: &str = r#"<!doctype html>
<html><body><p id="target">before</p>
<script>while (true) {}</script>
<script>document.getElementById('target').textContent = 'unreachable';</script>
</body></html>"#;

/// Builds nodes with the DOM API instead of parsing them.
pub const BUILDS_NODES: &str = r#"<!doctype html>
<html><body><ul id="list"></ul>
<script>
  const list = document.getElementById('list');
  for (const name of ['a', 'b', 'c']) {
    const item = document.createElement('li');
    item.textContent = name;
    item.className = 'item';
    list.appendChild(item);
  }
  list.setAttribute('data-count', String(list.children.length));
</script>
</body></html>"#;

/// Scripts write through `document.write`.
pub const DOCUMENT_WRITE: &str = r#"<!doctype html>
<html><body><div id="log"></div>
<script>document.write('<p id="written">written</p>');</script>
</body></html>"#;

/// The routes for every page above.
pub fn routes() -> Vec<(&'static str, crate::Route)> {
    use crate::Route;
    vec![
        ("/pages/inline-script", Route::html(INLINE_SCRIPT)),
        ("/pages/parser-blocking", Route::html(PARSER_BLOCKING)),
        ("/pages/external-script", Route::html(EXTERNAL_SCRIPT)),
        (
            "/pages/two-external-scripts",
            Route::html(TWO_EXTERNAL_SCRIPTS),
        ),
        ("/pages/dynamic-script", Route::html(DYNAMIC_SCRIPT)),
        ("/pages/timer", Route::html(TIMER)),
        ("/pages/microtask", Route::html(MICROTASK)),
        ("/pages/timer-chain", Route::html(TIMER_CHAIN)),
        (
            "/pages/recovers-from-throw",
            Route::html(RECOVERS_FROM_THROW),
        ),
        ("/pages/infinite-loop", Route::html(INFINITE_LOOP)),
        ("/pages/builds-nodes", Route::html(BUILDS_NODES)),
        (
            "/scripts/external.js",
            Route::script("document.getElementById('target').textContent = 'external';"),
        ),
        (
            "/scripts/first.js",
            Route::script("document.getElementById('log').textContent += 'first,';"),
        ),
        (
            "/scripts/second.js",
            Route::script("document.getElementById('log').textContent += 'second';"),
        ),
        (
            "/scripts/dynamic.js",
            Route::script("document.getElementById('log').textContent += ',dynamic';"),
        ),
        (
            "/scripts/missing.js",
            Route::status(404, "console.error('missing')"),
        ),
        (
            "/scripts/slow.js",
            Route::script("document.getElementById('log').textContent += 'slow';"),
        ),
        (
            "/pages/empty",
            Route::html("<!doctype html><title>Empty</title>"),
        ),
        ("/robots.txt", Route::text("text/plain", "")),
    ]
}
