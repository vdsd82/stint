use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn snapshot_selectors_diffs_waits_and_navigation() {
    let mut server = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let mut call = |name: &str, args: Value, error: bool| {
        let msg = json!({"id":1,"jsonrpc":"2.0","method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(input, "{msg}").unwrap();
        let res: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(res["result"]["isError"], error, "{res}");
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str::<Value>(text).unwrap_or(Value::String(text.into()))
    };
    let page = json!({"url":"about:blank"});
    call("navigate", page.clone(), false);
    call(
        "evaluate",
        json!({"script":r##"
        document.body.innerHTML='<main><h2>Birds</h2><label for="q">Species</label><input id="q" required value="private"><button>Save</button><div hidden><button>Hidden</button></div><textarea>secret</textarea><span id="old" role="status">Ready</span></main>';
        const btn=document.querySelector("button");
        btn.addEventListener("click",()=>setTimeout(()=>{
          btn.textContent="Saved";
          document.querySelector("#old").remove();
          const a=document.createElement("button");a.id="next";a.textContent="Next";document.body.appendChild(a);
        },5)); true"##}),
        false,
    );
    let outline = call(
        "read",
        json!({"format":"snapshot","selector":"main"}),
        false,
    );
    for secret in ["private", "secret", "Hidden"] {
        assert!(!outline.to_string().contains(secret))
    }
    assert_eq!(outline["nodes"][1]["level"], 2);
    call("snapshot", json!({"diff":true}), true);
    call("snapshot", json!({"limit":501}), true);
    assert_eq!(
        call("snapshot", json!({"limit":1}), false)["truncated"],
        true
    );
    call("snapshot", json!({"limit":1,"diff":true}), true);
    let controls = call("snapshot", json!({"interactive":true}), false);
    assert_eq!(controls["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(controls["nodes"][0]["name"], "Species");
    assert_eq!(controls["nodes"][0]["required"], true);
    call("snapshot", json!({}), false);
    call(
        "click",
        json!({"selector":controls["nodes"][1]["selector"]}),
        false,
    );
    call(
        "wait_for",
        json!({"selector":"button","text":"Saved","timeout":1000}),
        false,
    );
    call(
        "wait_for",
        json!({"selector":"#old","absent":true,"timeout":0}),
        false,
    );
    call("wait_for", json!({"selector":"#old","timeout":0}), true);
    let diff = call("snapshot", json!({"diff":true}), false);
    assert_eq!(diff["changed"][0]["name"], "Saved", "{diff}");
    assert_eq!(diff["added"][0]["selector"], "#next");
    assert_eq!(diff["removed"], json!(["#old"]));
    assert_eq!(
        call("snapshot", json!({"diff":true}), false)["changed"],
        json!([])
    );
    call("navigate", page, false);
    call("snapshot", json!({"diff":true}), true);
    drop(input);
    assert!(server.wait().unwrap().success());
}
