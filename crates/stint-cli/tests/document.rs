//! Exercise more than the individual compatibility probes.
use serde_json::{Value, json};
use std::process::Command;
use stint_testing::{FixtureServer, Route};

#[test]
fn detached_trees_ranges_and_navigation() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt
        .block_on(FixtureServer::start(vec![(
            "/",
            Route::html(
                "<body><template><em>blue</em></template><a href='/here?q=1#top'>Home</a></body>",
            ),
        )]))
        .unwrap();
    let out=Command::new(env!("CARGO_BIN_EXE_stint")).args(["eval",&server.url("/"),"--script",r##"(()=>{
        const t=document.querySelector('template'),c=t.cloneNode(true);
        const d=new DOMParser().parseFromString('<title>Notes</title><p>abc<b>def</b>ghi</p><script>globalThis.leak=42</script>', 'text/html');
        const p=d.querySelector('p'), r=d.createRange();
        r.setStart(p.firstChild,1);r.setEnd(p.lastChild,2);
        const part=r.cloneRange().toString();
        r.selectNode(p.querySelector('b'));
        const a=document.querySelector('a');
        a.hash='next';a.search='q=2';a.pathname='/there';
        const m=new MutationObserver(()=>{});
        m.observe(document.body,{attributes:true,subtree:true,attributeOldValue:true,attributeFilter:['id']});
        a.id='one';a.className='ignored';a.id='two';
        const state={tab:1};
        history.pushState(state,'','/first');state.tab=3;
        history.pushState(null,'','/second');history.back();
        const tab=history.state.tab;
        history.replaceState({},'','/new?b=1#part');
        let rejected=false;
        try {history.pushState(null,'','https://other.invalid/')}catch(e){rejected=e.name==='SecurityError'}
        return [t.childNodes.length,c.content.textContent,d.title,document.querySelector('p')===null,typeof globalThis.leak,part,String(r),
           a.pathname,a.search,a.hash,m.takeRecords().map(x=>x.oldValue),tab,history.length,location.pathname,location.search,location.hash,
           document.URL===location.href,rejected,CSS.escape('0.α'),CSS.escape('-'),CSS.escape('a\u0000b')];
    })()"##]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let values: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        values,
        json!([
            0,
            "blue",
            "Notes",
            true,
            "undefined",
            "bcdefgh",
            "def",
            "/there",
            "?q=2",
            "#next",
            [null, "one"],
            1,
            3,
            "/new",
            "?b=1",
            "#part",
            true,
            true,
            "\\30 \\.α",
            "\\-",
            "a�b"
        ])
    );
}

#[test]
fn common_dom_members_answer_as_a_browser_does() {
    let out = Command::new(env!("CARGO_BIN_EXE_stint"))
        .args([
            "eval",
            "about:blank",
            "--script",
            r##"(()=>{
            const b=document.body;
            b.innerHTML='<div id=a contenteditable><p>one</p><!--c--><p>two</p></div>';
            const a=b.firstChild;
            const names=n=>n.nodeType===1?n.localName:n.nodeType===3?n.data:'#';
            const i=document.createNodeIterator(a), forward=[], back=[];
            for(let n;(n=i.nextNode());) forward.push(names(n));
            for(let n;(n=i.previousNode());) back.push(names(n));
            const s=getSelection();
            s.selectAllChildren(a.firstChild);
            const text=[String(s),s.rangeCount,s===document.getSelection()];
            s.removeAllRanges();
            const made=[document.childElementCount,document.firstElementChild.localName,
                typeof document.prepend,typeof document.replaceChildren];
            const editable=[a.firstChild.isContentEditable,b.isContentEditable];
            a.setHTMLUnsafe('<b>x</b>');
            performance.measure('since','navigationStart');
            let unknown=false;
            try {performance.measure('bad','nothing')} catch(e) {unknown=e.name}
            return [forward,back,text,s.rangeCount,made,editable,a.getHTML(),
                a.webkitMatchesSelector('#a'),unknown,typeof performance.toJSON().timeOrigin];
        })()"##,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let values: Value = serde_json::from_slice(&out.stdout).unwrap();
    let order = ["div", "p", "one", "#", "p", "two"];
    let mut reverse = order;
    reverse.reverse();
    assert_eq!(
        values,
        json!([
            order,
            reverse,
            ["one", 1, true],
            0,
            [1, "html", "function", "function"],
            [true, false],
            "<b>x</b>",
            true,
            "SyntaxError",
            "number"
        ])
    );
}

#[test]
fn create_html_document_makes_an_inert_detached_document() {
    let out = Command::new(env!("CARGO_BIN_EXE_stint"))
        .args([
            "eval",
            "about:blank",
            "--script",
            r##"(()=>{
            const d=document.implementation.createHTMLDocument('Draft');
            d.body.innerHTML='<p>inside</p><script>globalThis.leak=1</script>';
            return [d.title,d.nodeType,d.body.querySelector('p').textContent,
                document.querySelector('p')===null,typeof globalThis.leak,
                document.implementation.createHTMLDocument().querySelector('title')===null,
                document.implementation.createHTMLDocument('').querySelector('title')!==null];
        })()"##,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let values: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        values,
        json!(["Draft", 9, "inside", true, "undefined", true, true])
    );
}
