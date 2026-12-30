//! What `stint serve` answers under `/v1/`, described as OpenAPI for clients
//! and tools that read it.
use crate::{
    actions::ACTIONS,
    service::{FORMATS, PAGES},
};
use serde_json::{Value, json};

fn text(description: &str) -> Value {
    json!({"type":"string","description":description})
}

fn number(description: &str, least: u64, most: u64, usual: Option<u64>) -> Value {
    let mut schema =
        json!({"type":"integer","minimum":least,"maximum":most,"description":description});
    if let Some(usual) = usual {
        schema["default"] = usual.into();
    }
    schema
}

fn picture() -> Value {
    json!({"type":"object","description":"How a PNG or JPEG is made","additionalProperties":false,"properties":{
        "scale":{"type":"number","minimum":0.1,"maximum":4,"default":1,"description":"Pixels to each CSS pixel"},
        "dark":{"type":"boolean","default":false,"description":"Have the page as for someone who prefers dark colors"},
        "transparent":{"type":"boolean","default":false,"description":"Leave out the white behind a page without a background. PNG only"},
        "quality":number("How good a JPEG is",1,100,Some(92)),
        "selector":text("Picture only the first element this CSS selector matches"),
        "clip":{"type":"array","items":{"type":"number","minimum":0},"minItems":4,"maxItems":4,"description":"Picture only this part: x, y, width and height. Not with a selector"},
    }})
}

fn paper() -> Value {
    json!({"type":"object","description":"How a PDF is laid out. One page as long as the document without any of it","additionalProperties":false,"properties":{
        "paper":text("a3, a4, a5, letter, legal, tabloid, or a size such as 210mmx297mm"),
        "landscape":{"type":"boolean","default":false},
        "margin":text("One to four lengths, as CSS has them"),
        "pages":text("Which to keep, such as 1-3,5,8-"),
        "header":text("A line at the top of each page. {page}, {pages}, {title}, {url} and {date} stand for those"),
        "footer":text("The same at the bottom"),
        "noBackground":{"type":"boolean","default":false},
        "scale":{"type":"number","minimum":0.1,"maximum":2,"default":1},
    }})
}

/// What a request for a page may say.
fn page() -> Value {
    json!({
        "url":text("The page to load, over HTTP or HTTPS"),
        "session":text("An open session to load it in, or whose page to read"),
        "formats":{"type":"array","items":{"type":"string","enum":FORMATS},"description":"What to answer. Markdown unless fields or script are given"},
        "fields":{"type":"object","description":"Values to pick out, by the names to give them",
            "additionalProperties":{"type":"object","properties":{"selector":text("CSS selector"),"attribute":text("Read this attribute rather than the text"),"all":{"type":"boolean","default":false}},"additionalProperties":false}},
        "rows":text("CSS selector of elements to read the fields of, one by one"),
        "limit":number("The most of each list to answer",1,1000,Some(100)),
        "viewport":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4096},"minItems":2,"maxItems":2,"description":"Width and height"},
        "settle":number("How long to keep the page running after it has loaded, in milliseconds",0,5000,Some(0)),
        "headers":{"type":"object","additionalProperties":{"type":"string"},"description":"Sent with the page and what it loads"},
        "cookies":{"type":"array","items":{"$ref":"#/components/schemas/Cookie"},"description":"Set before the page is asked for"},
        "userAgent":text("Sent in place of Stint's own"),
        "timeout":number("How long the page may take to load, in milliseconds",1,120_000,Some(30_000)),
        "block":{"type":"array","items":{"type":"string"},"description":"Addresses not to ask for. * stands for anything"},
        "scripts":{"type":"boolean","default":true,"description":"Whether the page's scripts run"},
        "initScript":text("JavaScript to run before the page's own"),
        "waitFor":{"type":"object","properties":{"selector":text("Wait for this CSS selector to match"),"script":text("Wait for this expression to be true"),"timeout":number("Milliseconds",0,60_000,Some(10_000))},"additionalProperties":false},
        "actions":{"type":"array","maxItems":50,"items":{"type":"object","properties":{"name":{"type":"string","enum":ACTIONS},"arguments":{"type":"object"}},"required":["name"]},"description":"Done in order before the page is read"},
        "script":text("JavaScript to run once that is done. Its value is data.result"),
        "bestAttempt":{"type":"boolean","default":false,"description":"Read the page all the same when waiting or an action fails"},
        "fullPage":{"type":"boolean","default":false,"description":"Picture the whole page, not only its first screen"},
        "retries":number("How often to ask again when a server fails or is busy, waiting longer each time or as long as it says",0,5,Some(0)),
        "maxTokens":number("About how many tokens one of the chunks may have",50,100_000,Some(500)),
        "audit":{"type":"object","properties":{"links":{"type":"boolean","default":false,"description":"Follow the page's links, up to 200, and name the broken ones"}},"additionalProperties":false},
        "picture":picture(),
        "paper":paper(),
        "previous":{"type":"object","description":"Earlier data, to be told which parts of it changed"},
    })
}

/// The parts of `page` with these left out, and `more` put in.
fn with(out: &[&str], more: Value) -> Value {
    let mut parts = page();
    if let (Some(parts), Value::Object(more)) = (parts.as_object_mut(), more) {
        parts.retain(|name, _| !out.contains(&&**name));
        parts.extend(more);
    }
    json!({"type":"object","properties":parts,"additionalProperties":false})
}

/// What each endpoint takes.
fn body(route: &str) -> Value {
    let patterns = |description: &str| json!({"type":"array","items":{"type":"string"},"description":description});
    let sitemap = |usual: &str| json!({"type":"string","enum":["include","skip","only"],"default":usual,"description":"Whether to read the site's sitemaps"});
    let mut schema = match route {
        "batch/scrape" => with(
            &["url", "session", "actions", "previous"],
            json!({"urls":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":20}}),
        ),
        "parse" => {
            let parts = page();
            let kept = ["formats", "fields", "rows", "limit"];
            let mut kept: serde_json::Map<_, _> = kept
                .iter()
                .map(|name| ((*name).into(), parts[*name].clone()))
                .collect();
            kept.insert(
                "html".into(),
                text("The document to read. Its scripts do not run"),
            );
            json!({"type":"object","properties":kept,"additionalProperties":false})
        }
        "map" => with(
            &["formats"],
            json!({"sitemap":sitemap("skip"),"search":text("Only addresses with all of these words")}),
        ),
        "screenshot" | "pdf" => with(
            &[],
            json!({"html":text("A document to picture, in place of a url")}),
        ),
        "crawl" => json!({"type":"object","additionalProperties":false,"properties":{
            "url":text("Where to start"),
            "limit":number("The most pages to read",1,1000,Some(50)),
            "maxDepth":number("How many links from the start to go",0,20,Some(3)),
            "include":patterns("Only addresses like these. * stands for anything, and one that starts with / is about the path"),
            "exclude":patterns("No addresses like these"),
            "sitemap":sitemap("include"),
            "subdomains":{"type":"boolean","default":false},
            "obeyRobots":{"type":"boolean","default":true,"description":"Do not ask for what the site's robots.txt refuses a crawler"},
            "delay":number("The least time between two requests to a host, in milliseconds",0,60_000,Some(0)),
            "concurrency":number("Pages read at once",1,8,Some(2)),
            "scrape":with(&["url","session","previous"], json!({})),
            "webhook":{"type":"object","required":["url"],"additionalProperties":false,"description":"Where to POST what became of the crawl, as JSON","properties":{
                "url":{"type":"string"},
                "headers":{"type":"object","additionalProperties":{"type":"string"},"description":"Sent with it, such as a secret its receiver knows"},
                "events":{"type":"array","items":{"type":"string","enum":["page","completed"]},"description":"page for each page as it is read, completed for the summary at the end. completed alone unless given"},
            }},
        }}),
        _ => with(&[], json!({})),
    };
    schema["required"] = match route {
        "batch/scrape" => json!(["urls"]),
        "parse" => json!(["html"]),
        "evaluate" => json!(["script"]),
        "extract" => json!(["fields"]),
        "crawl" => json!(["url"]),
        _ => json!([]),
    };
    schema
}

fn operation(summary: &str, body: Option<Value>, more: &[(&str, &str)]) -> Value {
    let answer = |description: &str, schema: Value| json!({"description":description,"content":{"application/json":{"schema":schema}}});
    let mut responses = json!({
        "200":answer("Done", json!({"type":"object"})),
        "400":answer("Not done, and why", json!({"$ref":"#/components/schemas/Error"})),
    });
    for (status, description) in more {
        responses[*status] = if *status == "204" {
            json!({ "description": description })
        } else {
            answer(description, json!({"$ref":"#/components/schemas/Error"}))
        };
    }
    let mut operation = json!({"summary":summary,"responses":responses});
    if let Some(schema) = body {
        operation["requestBody"] =
            json!({"required":true,"content":{"application/json":{"schema":schema}}});
    }
    operation
}

pub fn document() -> Value {
    let mut paths = json!({});
    for route in PAGES {
        let summary = match *route {
            "scrape" => "Load a page and answer it in the formats asked for",
            "batch/scrape" => "Load up to twenty pages, each in a session of its own",
            "parse" => "Read supplied HTML without running its scripts",
            "extract" => "Pick values out of a page",
            "evaluate" => "Run a script in a page and answer its value",
            "content" => "The page's HTML after its scripts ran",
            "markdown" => "The page as Markdown",
            "links" => "The page's links",
            "map" => "The addresses of a site",
            "download" => {
                "A file: the one at an address, or what the actions on a page give. Raw for Accept: application/octet-stream"
            }
            "audit" => "What is amiss with a page: search, accessibility, performance and security",
            "brand" => "A site's brand: logos, colors, fonts, profiles and company details",
            "screenshot" => "A picture of the page, raw for Accept: image/png or image/jpeg",
            _ => "The page as a PDF, raw for Accept: application/pdf",
        };
        let busy = [("503", "Every page is busy")];
        paths[format!("/v1/{route}")] =
            json!({"post":operation(summary, Some(body(route)), &busy)});
    }
    let missing = [("404", "There is none")];
    let gone = [("204", "Done"), ("404", "There is none")];
    paths["/v1/health"] = json!({"get":operation("The version and what it can answer", None, &[])});
    paths["/v1/openapi.json"] = json!({"get":operation("This description", None, &[])});
    paths["/v1/crawl"] = json!({
        "get":operation("The crawls that are kept", None, &[]),
        "post":operation("Start reading a site", Some(body("crawl")), &[("429", "Too many crawls")]),
    });
    let query = |name: &str, usual: u64| json!({"name":name,"in":"query","schema":{"type":"integer","minimum":0,"default":usual}});
    let id = json!([{"name":"id","in":"path","required":true,"schema":{"type":"string"}}]);
    paths["/v1/crawl/{id}"] = json!({
        "parameters":id,
        "get":operation("How a crawl is going, and its results. next is where to go on from", None, &missing),
        "delete":operation("Cancel a crawl, or forget one that is over", None, &missing),
    });
    paths["/v1/crawl/{id}"]["get"]["parameters"] = json!([query("offset", 0), query("limit", 20)]);
    paths["/v1/sessions"] = json!({
        "get":operation("The open sessions", None, &[]),
        "post":operation("Open a session, which keeps its page and its cookies", None, &[("429", "Too many sessions")]),
    });
    paths["/v1/sessions/{id}"] = json!({
        "parameters":id,
        "get":operation("What page a session is on", None, &missing),
        "delete":operation("Close a session", None, &gone),
    });
    let cookies = json!({"type":"object","properties":{"cookies":{"type":"array","items":{"$ref":"#/components/schemas/Cookie"}}},"required":["cookies"]});
    paths["/v1/sessions/{id}/cookies"] = json!({
        "parameters":id,
        "get":operation("A session's cookies, which are its login", None, &missing),
        "put":operation("Give a session cookies", Some(cookies), &missing),
        "delete":operation("Forget a session's cookies", None, &gone),
    });
    json!({
        "openapi":"3.1.0",
        "info":{"title":"Stint","version":stint_core::VERSION,"description":"Load pages, run their scripts and read what they left behind."},
        "paths":paths,
        "components":{
            "securitySchemes":{"token":{"type":"http","scheme":"bearer","description":"Needed only of a server that was started with a token"}},
            "schemas":{
                "Error":{"type":"object","properties":{"error":text("What went wrong"),"code":{"type":"string","enum":crate::openapi::CODES}},"required":["error"]},
                "Cookie":{"type":"object","properties":{"name":{"type":"string"},"value":{"type":"string"},"domain":text("With a leading dot, the hosts below it get it too"),"url":text("The page it is for, in place of a domain"),"path":{"type":"string","default":"/"},"expires":{"type":"number","description":"Seconds since 1970, or -1"},"httpOnly":{"type":"boolean"},"secure":{"type":"boolean"},"sameSite":{"type":"string","enum":["Strict","Lax","None"]}},"required":["name","value"]},
            },
        },
        "security":[{},{"token":[]}],
    })
}

/// What goes wrong, for programs to go by.
pub const CODES: &[&str] = &[
    "invalid_request",
    "unknown_session",
    "load_failed",
    "wait_timeout",
    "action_failed",
    "script_failed",
    "page_failed",
    "redirected",
    "too_large",
    "too_many",
    "busy",
    "unauthorized",
    "not_found",
    "wrong_method",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A value the schema allows, for a request that is only parsed.
    fn sample(schema: &Value) -> Value {
        match schema["type"].as_str() {
            Some("integer" | "number") => schema["minimum"].clone(),
            Some("boolean") => json!(true),
            Some("array") => match schema["minItems"].as_u64() {
                Some(n) => Value::Array(vec![sample(&schema["items"]); n as usize]),
                None => json!([]),
            },
            Some("object") => {
                let parts = schema["properties"].as_object().into_iter().flatten();
                Value::Object(parts.map(|(k, v)| (k.clone(), sample(v))).collect())
            }
            _ => schema["enum"].get(0).cloned().unwrap_or_else(|| json!("x")),
        }
    }

    #[test]
    fn what_is_described_is_what_is_taken() {
        for route in PAGES {
            let request = sample(&body(route));
            let taken = serde_json::from_value::<crate::service::Request>(request.clone());
            assert!(taken.is_ok(), "{route}: {:?}\n{request}", taken.err());
        }
        crate::crawl::accepts(&sample(&body("crawl"))).unwrap();
    }
}
