//! Reading IDL: what the parser keeps, and what it refuses.

use stint_codegen::{Config, Idl, IdlType, Member, Wrapper, bindings, parse};

fn read(text: &str) -> Idl {
    parse(&[("test.widl", text)]).expect("reads")
}

/// The value of the extended attribute `name` before `member`.
fn value_of<'a>(member: &'a Member, name: &str) -> Option<&'a str> {
    member
        .ext()
        .iter()
        .find(|ext| ext.name == name)
        .and_then(|ext| ext.value.as_deref())
}

#[test]
fn an_interface_with_every_kind_of_member() {
    let idl = read(
        "[Exposed=Window]
         interface Node {
           const unsigned short ELEMENT_NODE = 1;
           [LegacyNullToEmptyString] attribute DOMString nodeValue;
           readonly attribute Node? parentNode;
           undefined appendChild(Node node);
           attribute DOMString nodeName;
         };

         partial interface Node {
           readonly attribute boolean isConnected;
         };

         interface mixin ParentNode {
           readonly attribute Element firstElementChild;
         };
         Node includes ParentNode;
        ",
    );
    let node = idl.interface("Node").expect("Node");
    assert_eq!(node.name, "Node");
    assert_eq!(node.parent, None);
    assert_eq!(node.value_of("Exposed"), Some("Window"));
    assert!(!node.partial);
    assert_eq!(
        node.members.len(),
        7,
        "the partial's and the mixin's are in"
    );

    let names: Vec<&str> = node
        .members
        .iter()
        .filter_map(|member| member.name())
        .collect();
    for name in [
        "ELEMENT_NODE",
        "nodeValue",
        "parentNode",
        "appendChild",
        "nodeName",
        "isConnected",
        "firstElementChild",
    ] {
        assert!(names.contains(&name), "{name} in {names:?}");
    }

    let Some(Member::Constant(constant)) = node.member("ELEMENT_NODE") else {
        panic!("a constant");
    };
    assert_eq!(constant.type_, IdlType::UnsignedShort);

    let Some(Member::Attribute(value)) = node.member("nodeValue") else {
        panic!("an attribute");
    };
    assert!(!value.readonly);
    assert!(value.has("LegacyNullToEmptyString"));

    let Some(Member::Attribute(parent)) = node.member("parentNode") else {
        panic!("an attribute");
    };
    assert!(parent.readonly);
    assert_eq!(
        parent.type_,
        IdlType::Nullable(Box::new(IdlType::Named("Node".to_owned())))
    );
    assert!(parent.type_.is_nullable());
    assert_eq!(parent.type_.named(), Some("Node"));

    let Some(Member::Operation(append)) = node.member("appendChild") else {
        panic!("an operation");
    };
    assert_eq!(append.return_type, IdlType::Undefined);
    assert_eq!(append.args.len(), 1);
    assert_eq!(append.args[0].name, "node");
    assert!(!append.args[0].optional);
    assert_eq!(append.required(), 1);

    // Mixins are gone once they are applied.
    assert!(idl.interface("ParentNode").is_none());
    assert!(idl.includes.is_empty());
}

#[test]
fn an_includes_needs_its_interface() {
    let error = bindings(
        &[
            ("a.widl", "interface Node {}; interface mixin Parent {};"),
            ("b.widl", "Fragment includes Parent;"),
        ],
        &Config {
            known: &[],
            kept: &[],
        },
    )
    .unwrap_err();
    assert_eq!(
        error.0,
        "`Fragment includes Parent`, but there is no `interface Fragment`"
    );
}

#[test]
fn an_extended_attribute_says_what_a_standards_idl_has_it_say() {
    let idl = read(
        "[Exposed=*, LegacyWindowAlias=webkitURL, Serializable]
         interface URL {
           [NewObject] static URL? parse(USVString url, optional USVString base);
           [SameObject] readonly attribute URLSearchParams searchParams;
           [CEReactions, PutForwards=href] attribute DOMString hash;
           [Default] undefined omit();
         };

         [Exposed=(Window,Worker,Worklet), Pref=\"dom.webidl.thing.enabled\"]
         interface Elsewhere {};",
    );
    let url = idl.interface("URL").expect("URL");
    assert_eq!(url.value_of("Exposed"), Some("*"));
    assert_eq!(url.value_of("LegacyWindowAlias"), Some("webkitURL"));
    assert_eq!(url.value_of("Serializable"), None);
    let parse = url.member("parse").expect("parse");
    assert_eq!(value_of(parse, "NewObject"), None);
    let search_params = url.member("searchParams").expect("searchParams");
    assert_eq!(value_of(search_params, "SameObject"), None);
    let hash = url.member("hash").expect("hash");
    assert_eq!(value_of(hash, "CEReactions"), None);
    assert_eq!(value_of(hash, "PutForwards"), Some("href"));
    let elsewhere = idl.interface("Elsewhere").expect("Elsewhere");
    assert_eq!(
        elsewhere.value_of("Exposed"),
        Some("(Window,Worker,Worklet)")
    );
    assert_eq!(
        elsewhere.value_of("Pref"),
        Some("\"dom.webidl.thing.enabled\"")
    );
}

#[test]
fn arguments_of_every_shape() {
    let idl = read(
        r#"interface Watcher : Node {
           undefined go(optional long times = 3, optional DOMString what = "a\"b",
                        optional double scale = -1.5, optional unrestricted float looseness = NaN,
                        optional long? maybe = null, optional boolean force = true,
                        optional unsigned long long big = Infinity, optional byte small = -7,
                        optional float fine = -Infinity);
           undefined take(any thing, object raw, sequence<Node> list, record<DOMString, long> table,
                          FrozenArray<double> frozen, Promise<DOMString> later,
                          (DOMString or long) choice, (Event or undefined)? event);
           undefined variadic(Node... nodes);
           undefined clamped([EnforceRange] octet small, [Clamp] byte tiny, [LegacyNullToEmptyString] DOMString text);
         };"#,
    );
    let watcher = idl.interface("Watcher").expect("Watcher");
    let Some(Member::Operation(go)) = watcher.member("go") else {
        panic!("an operation");
    };
    assert_eq!(go.required(), 0);
    let shown: Vec<String> = go
        .args
        .iter()
        .map(|arg| format!("{:?}", arg.default))
        .collect();
    assert_eq!(
        shown,
        [
            "Some(Integer(3))",
            "Some(Str(\"a\\\"b\"))",
            "Some(Float(-1.5))",
            "Some(Float(NaN))",
            "Some(Null)",
            "Some(Bool(true))",
            "Some(Float(inf))",
            "Some(Integer(-7))",
            "Some(Float(-inf))",
        ]
    );

    let Some(Member::Operation(take)) = watcher.member("take") else {
        panic!("an operation");
    };
    let types = [
        IdlType::Any,
        IdlType::Object,
        IdlType::Sequence(Box::new(IdlType::Named("Node".to_owned()))),
        IdlType::Record(Box::new(IdlType::DomString), Box::new(IdlType::Long)),
        IdlType::FrozenArray(Box::new(IdlType::Double)),
        IdlType::Promise(Box::new(IdlType::DomString)),
        IdlType::Union(vec![IdlType::DomString, IdlType::Long]),
        IdlType::Nullable(Box::new(IdlType::Union(vec![
            IdlType::Named("Event".to_owned()),
            IdlType::Undefined,
        ]))),
    ];
    for (arg, type_) in take.args.iter().zip(types) {
        assert_eq!(arg.type_, type_);
    }

    let Some(Member::Operation(variadic)) = watcher.member("variadic") else {
        panic!("an operation");
    };
    assert!(variadic.args[0].variadic);

    let Some(Member::Operation(clamped)) = watcher.member("clamped") else {
        panic!("an operation");
    };
    assert!(clamped.args[0].has("EnforceRange"));
    assert!(!clamped.args[0].has("Clamp"));
    assert!(clamped.args[1].has("Clamp"));
    assert!(clamped.args[2].has("LegacyNullToEmptyString"));
}

#[test]
fn the_rest_of_a_file() {
    let idl = read(
        "enum Finish { \"keep\", \"poweroff\" };
         dictionary WatchInit { boolean capture = false; required DOMString name; };
         callback Handler = undefined (DOMString why);
         typedef long long Stamp;
         interface Ticker : Node { undefined at(Stamp time); };
         callback interface CallbackInterface { undefined handle(); };
         namespace MathUtils { double pi(); };",
    );
    assert_eq!(idl.enums[0].name, "Finish");
    assert_eq!(idl.enums[0].values, ["keep", "poweroff"]);
    assert_eq!(idl.dictionaries[0].name, "WatchInit");
    assert!(!idl.dictionaries[0].members[0].required);
    assert!(idl.dictionaries[0].members[1].required);
    assert_eq!(idl.callbacks[0].name, "Handler");
    assert_eq!(idl.callbacks[0].args.len(), 1);
    assert_eq!(idl.typedefs[0].name, "Stamp");
    let ticker = idl.interface("Ticker").expect("Ticker");
    let Some(Member::Operation(at)) = ticker.member("at") else {
        panic!("an operation");
    };
    // The typedef's name stands for its type.
    assert_eq!(at.args[0].type_, IdlType::LongLong);
    let callback = idl
        .interface("CallbackInterface")
        .expect("CallbackInterface");
    // A callback interface is a type a script passes a function for, not an interface with members to bind.
    assert!(callback.callback);
    assert!(!ticker.callback);
}

#[test]
fn comments_and_numbers() {
    let idl = read(
        "// A line.
         /* A block
            over lines. */
         interface Flags : Node {
           const long A = 0x10; // hex
           const long B = -2;
           const double C = 1.5e3;
         };",
    );
    let flags = idl.interface("Flags").expect("Flags");
    let Some(Member::Constant(a)) = flags.member("A") else {
        panic!("a constant");
    };
    assert_eq!(format!("{:?}", a.value), "Integer(16)");
    let Some(Member::Constant(b)) = flags.member("B") else {
        panic!("a constant");
    };
    assert_eq!(format!("{:?}", b.value), "Integer(-2)");
    let Some(Member::Constant(c)) = flags.member("C") else {
        panic!("a constant");
    };
    assert_eq!(format!("{:?}", c.value), "Float(1500.0)");
}

#[test]
fn the_parser_refuses() {
    let cases: [(&str, &str); 8] = [
        (
            "interface A { undefined go( };",
            "test.widl:1:29: expected a type, found `}`",
        ),
        (
            "interface A { attribute DOMString x;",
            "test.widl:1:37: the interface is never closed, found the end of the file",
        ),
        (
            "interface A { attribute DOMString x\n undefined go(5); };",
            "test.widl:2:2: expected `;`, found `undefined`",
        ),
        (
            "interface A { const long X = }; };",
            "test.widl:1:31: expected a value, found `;`",
        ),
        (
            "interface A { undefined go(long a };",
            "test.widl:1:35: expected `)`, found `}`",
        ),
        (
            "interface A { attribute 5 x; };",
            "test.widl:1:25: expected a type, found `5`",
        ),
        (
            "interface A {}; what",
            "test.widl:1:17: expected a definition, found `what`",
        ),
        (
            "interface A { attribute DOMString x; /* open",
            "comment at byte 37 is never closed",
        ),
    ];
    for (text, expected) in cases {
        let error = parse(&[("test.widl", text)]).unwrap_err();
        assert_eq!(error.0, expected, "{text}");
    }
}

#[test]
fn the_resolver_refuses() {
    let cases: [(&str, &str); 9] = [
        (
            "interface A : Node { attribute DOMString x; attribute DOMString x; };",
            "A.x: the attribute is declared twice",
        ),
        (
            "interface A { const long X = 1; const long X = 2; };",
            "A.X: the constant is declared twice",
        ),
        (
            "interface A { undefined go(long a, optional long b, long c); };",
            "A.go: argument `c` is not optional, but follows one that is",
        ),
        (
            "interface A { undefined go(long... a, long b); };",
            "A.go: the variadic argument `a` must be the last",
        ),
        (
            "interface A { undefined go(long a = 1); };",
            "A.go: argument `a` has a default value but is not optional",
        ),
        (
            "interface A {}; interface A {};",
            "interface `A` is declared twice",
        ),
        (
            "partial interface Missing {};",
            "`partial interface Missing` completes nothing: there is no `interface Missing`",
        ),
        (
            "A includes Nobody;",
            "`A includes Nobody`, but there is no `interface mixin Nobody`",
        ),
        (
            "dictionary Empty {}; partial dictionary Nothing { long a; };",
            "`partial dictionary Nothing` completes nothing",
        ),
    ];
    for (text, expected) in cases {
        let error = parse(&[("test.widl", text)]).unwrap_err();
        assert_eq!(error.0, expected, "{text}");
    }
}

#[test]
fn a_typedef_declared_twice_is_refused() {
    let error = parse(&[
        ("a.widl", "typedef long Stamp;"),
        ("b.widl", "typedef short Stamp;"),
    ])
    .unwrap_err();
    assert_eq!(error.0, "typedef `Stamp` is declared twice");
}

#[test]
fn overloads_are_numbered_in_the_order_they_come() {
    let idl = read(
        "interface A : Node {
           undefined go();
           undefined go(long a);
           undefined go(long a, long b);
         };",
    );
    let a = idl.interface("A").expect("A");
    let overloads: Vec<usize> = a
        .members
        .iter()
        .filter_map(|member| match member {
            Member::Operation(operation) => Some(operation.overload),
            _ => None,
        })
        .collect();
    assert_eq!(overloads, [0, 1, 2]);
}

#[test]
fn an_undocumented_parent_says_so() {
    let idl = "interface ProcessingInstruction : CharacterData {};";
    let config = Config {
        known: &[],
        kept: &[],
    };
    let error = bindings(&[("pi.widl", idl)], &config).unwrap_err();
    assert_eq!(
        error.0,
        "nothing says what wraps `CharacterData`: describe it, or list it in `Config::known`"
    );
    let config = Config {
        known: &[("CharacterData", Wrapper::Node)],
        kept: &[],
    };
    let rust = bindings(&[("pi.widl", idl)], &config).expect("binds");
    assert!(rust.contains("pub mod processing_instruction {"), "{rust}");
    assert!(
        rust.contains("pub const PARENT: Option<&str> = Some(\"CharacterData\");"),
        "{rust}"
    );
}

#[test]
fn files_are_read_in_the_order_given() {
    let config = Config {
        known: &[("Node", Wrapper::Node)],
        kept: &[],
    };
    let rust = bindings(
        &[
            ("b.widl", "interface Zed : Node {};"),
            ("a.widl", "interface Alpha : Node {};"),
        ],
        &config,
    )
    .expect("binds");
    // Sorted by name, whatever order the files came in.
    let alpha = rust.find("pub mod alpha").expect("alpha");
    let zed = rust.find("pub mod zed").expect("zed");
    assert!(alpha < zed, "{rust}");
}
