//! The Rust the generator writes, for IDL of every shape it takes.

use stint_codegen::{Config, Wrapper, bindings};

fn emit(idl: &str) -> String {
    bindings(
        &[("test.widl", idl)],
        &Config {
            known: &[("Node", Wrapper::Node)],
            kept: &[],
        },
    )
    .expect("binds")
}

fn refuses(idl: &str) -> String {
    bindings(
        &[("test.widl", idl)],
        &Config {
            known: &[("Node", Wrapper::Node)],
            kept: &[],
        },
    )
    .unwrap_err()
    .0
}

/// Every line in `lines` is in `rust`.
fn has(rust: &str, lines: &[&str]) {
    for line in lines {
        assert!(rust.contains(line), "missing {line:?} in\n{rust}");
    }
}

#[test]
fn a_node_interface() {
    let rust = emit(
        "interface Thing : Node {
            [LegacyNullToEmptyString] attribute DOMString data;
            readonly attribute unsigned long length;
            attribute Node? next;
            undefined appendData(DOMString data);
            undefined insertData(unsigned long offset, DOMString data);
            Node? take(optional Node other, optional unsigned long count = 1, optional double scale = 1.5);
            undefined gather(Node... nodes);
            const unsigned short THING_NODE = 7;
        };",
    );
    has(
        &rust,
        &[
            "pub const INTERFACE: Interface = Interface::Thing;",
            "pub const PARENT: Option<&str> = Some(\"Node\");",
            "fn a_data_get<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {",
            "glue::node_method(scope, &args, &mut rv, |cx, this| -> Result<String, Thrown> {",
            "native::thing::get_data(cx, this)",
            "let value = glue::null_to_empty_string(cx, args.get(0))?;",
            "native::thing::set_data(cx, this, value)",
            "|cx, this| -> Result<u32, Thrown> {",
            "|cx, this| -> Result<Option<NodeKey>, Thrown> {",
            "let value = glue::nullable(cx, args.get(0), |cx, value| glue::node_of(cx, value, Interface::Node, glue::Of::setter(\"next\", \"Thing\")))?;",
            "glue::require(cx, &args, 1, \"appendData\", \"Thing\")?;",
            "let arg0 = glue::dom_string(cx, args.get(0))?;",
            "native::thing::append_data(cx, this, arg0)",
            "let arg0 = glue::unsigned_long(cx, args.get(0))?;",
            "let arg1 = glue::dom_string(cx, args.get(1))?;",
            "native::thing::insert_data(cx, this, arg0, arg1)",
            "let arg0 = glue::optional(cx, args.get(0), |cx, value| glue::node_of(cx, value, Interface::Node, glue::Of::argument(\"take\", \"Thing\", 1)))?;",
            "let arg1 = glue::optional(cx, args.get(1), |cx, value| glue::unsigned_long(cx, value))?.unwrap_or(1);",
            "let arg2 = glue::optional(cx, args.get(2), |cx, value| glue::double(cx, value))?.unwrap_or(1.5);",
            "native::thing::take(cx, this, arg0, arg1, arg2)",
            "let arg0 = glue::rest(cx, &args, 0, |cx, value| glue::node_of(cx, value, Interface::Node, glue::Of::argument(\"gather\", \"Thing\", 1)))?;",
            "glue::method(scope, interface, \"appendData\", 1, m_append_data);",
            "glue::method(scope, interface, \"take\", 0, m_take);",
            "glue::method(scope, interface, \"gather\", 0, m_gather);",
            "glue::attribute(scope, interface, \"data\", a_data_get, a_data_set);",
            "glue::readonly_attribute(scope, interface, \"length\", a_length_get);",
            "glue::constant(scope, interface, \"THING_NODE\", 7);",
            "MemberInfo { name: \"take\", kind: Kind::Method, length: 0 },",
            "MemberInfo { name: \"data\", kind: Kind::Attribute { readonly: false }, length: 0 },",
            "MemberInfo { name: \"THING_NODE\", kind: Kind::Constant(7), length: 0 },",
            "    thing::install(scope, templates);",
        ],
    );
    assert!(!rust.contains("a_length_set"), "{rust}");
    assert!(!rust.contains("glue::construct"), "{rust}");
}

#[test]
fn an_interface_scripts_build() {
    let rust = emit(
        "interface Place {
            constructor(USVString spec, optional USVString base);
            static boolean canParse(USVString spec, optional USVString base);
            static Place? find(USVString spec);
            stringifier attribute USVString href;
            readonly attribute Place other;
            undefined pass((Place or DOMString) thing, sequence<long> counts, optional sequence<any> rest = []);
            attribute Node? owner;
            undefined take(optional sequence<Node> nodes);
        };",
    );
    has(
        &rust,
        &[
            "pub const INTERFACE: Interface = Interface::Place;",
            "pub const PARENT: Option<&str> = None;",
            "fn c_place<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {",
            "glue::construct(scope, &args, &mut rv, INTERFACE, |cx| -> Result<NodeKey, Thrown> {",
            "glue::require_construct(cx, &args, 1, \"Place\")?;",
            "let arg0 = glue::dom_string(cx, args.get(0))?;",
            "let arg1 = glue::optional(cx, args.get(1), |cx, value| glue::dom_string(cx, value))?;",
            "native::place::construct(cx, arg0, arg1)",
            "fn s_can_parse<'s, 'i>(",
            "glue::function(scope, &args, &mut rv, |cx| -> Result<bool, Thrown> {",
            "glue::require(cx, &args, 1, \"canParse\", \"Place\")?;",
            "native::place::can_parse(cx, arg0, arg1)",
            "|cx| -> Result<Option<Platform>, Thrown> {",
            "native::place::find(cx, arg0)",
            "glue::static_method(scope, templates, INTERFACE, \"canParse\", 1, s_can_parse);",
            "glue::static_method(scope, templates, INTERFACE, \"find\", 1, s_find);",
            "glue::object_method(scope, &args, &mut rv, |cx, this| -> Result<String, Thrown> {",
            "native::place::get_href(cx, this)",
            "fn m_to_string<'s, 'i>(",
            "glue::method(scope, interface, \"toString\", 0, m_to_string);",
            "|cx, this| -> Result<Platform, Thrown> {",
            "let arg0 = glue::any(cx, args.get(0))?;",
            "let arg1 = glue::sequence(cx, args.get(1), |cx, value| glue::long(cx, value))?;",
            // A sequence of what the native function reads itself comes as the array.
            "let arg2 = match glue::optional(cx, args.get(2), |cx, value| glue::any(cx, value))? { Some(value) => value, None => glue::Js(glue::empty_array(cx).cast()) };",
            // A union: what the native function reads itself.
            "|cx, this| -> Result<(), Thrown> {",
            "let value = glue::nullable(cx, args.get(0), |cx, value| glue::node_of(cx, value, Interface::Node, glue::Of::setter(\"owner\", \"Place\")))?;",
            "Interface::Place => Some((place::c_place.map_fn_to(), 1)),",
            "MemberInfo { name: \"constructor\", kind: Kind::Constructor, length: 1 },",
            "MemberInfo { name: \"canParse\", kind: Kind::Static, length: 1 },",
            // And the `toString` the stringifier adds.
            "MemberInfo { name: \"toString\", kind: Kind::Method, length: 0 },",
        ],
    );
    assert!(!rust.contains("glue::node_method"), "{rust}");
    assert_eq!(rust.matches("fn m_to_string<").count(), 1, "{rust}");
    assert_eq!(
        rust.matches("MemberInfo { name: \"toString\"").count(),
        1,
        "{rust}"
    );
}

#[test]
fn where_an_interface_is_exposed_is_kept() {
    // An interface without `[Exposed]` is on every global.
    let rust = bindings(
        &[(
            "test.widl",
            "interface Loose {};\n\
             [Exposed=Window] interface Here {}\n\
             [Exposed=(Window,Worker)] interface Both {}\n\
             [Exposed=(DedicatedWorker,Worklet)] interface Deep {}\n\
             [Exposed=*] interface Every {};",
        )],
        &Config {
            known: &[],
            kept: &[],
        },
    )
    .expect("binds");
    has(
        &rust,
        &[
            "name: \"Loose\",\n        parent: None,\n        exposed: &[],",
            "name: \"Here\",\n        parent: None,\n        exposed: &[\"Window\"],",
            "name: \"Both\",\n        parent: None,\n        exposed: &[\"Window\", \"Worker\"],",
            "name: \"Deep\",\n        parent: None,\n        exposed: &[\"DedicatedWorker\", \"Worklet\"],",
            "name: \"Every\",\n        parent: None,\n        exposed: &[\"*\"],",
        ],
    );
}

#[test]
fn a_static_takes_what_the_native_function_reads_itself() {
    // `Blob` is described nowhere in the IDL: `Config::known` says it goes
    // through as it is, for the native function to read.
    let rust = bindings(
        &[(
            "test.widl",
            "interface Store {
                static DOMString keep(Blob blob);
                static undefined release(USVString url);
            };",
        )],
        &Config {
            known: &[("Blob", Wrapper::Kept)],
            kept: &[],
        },
    )
    .expect("binds");
    has(
        &rust,
        &[
            "fn s_keep<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {",
            "glue::function(scope, &args, &mut rv, |cx| -> Result<String, Thrown> {",
            "glue::require(cx, &args, 1, \"keep\", \"Store\")?;",
            "let arg0 = glue::any(cx, args.get(0))?;",
            "native::store::keep(cx, arg0)",
            "fn s_release<'s, 'i>(scope: &mut PinScope<'s, 'i>, args: Args<'s>, mut rv: Rv<'s>) {",
            "glue::function(scope, &args, &mut rv, |cx| -> Result<(), Thrown> {",
            "let arg0 = glue::dom_string(cx, args.get(0))?;",
            "native::store::release(cx, arg0)",
            "glue::static_method(scope, templates, INTERFACE, \"keep\", 1, s_keep);",
            "glue::static_method(scope, templates, INTERFACE, \"release\", 1, s_release);",
            "MemberInfo { name: \"keep\", kind: Kind::Static, length: 1 },",
            "MemberInfo { name: \"release\", kind: Kind::Static, length: 1 },",
        ],
    );
    // A type only the configuration names is no interface of its own.
    assert!(!rust.contains("Interface::Blob"), "{rust}");
    assert!(!rust.contains("pub mod blob"), "{rust}");
}

#[test]
fn a_to_string_the_idl_names_wins_over_a_stringifier() {
    let rust =
        emit("interface Place { stringifier attribute USVString href; DOMString toString(); };");
    assert_eq!(rust.matches("fn m_to_string<").count(), 1, "{rust}");
    assert!(
        rust.contains("native::place::to_string(cx, this)"),
        "{rust}"
    );
    assert!(!rust.contains("the stringifier attribute"), "{rust}");
    // Once in the summary, for the one `toString`.
    assert_eq!(
        rust.matches("MemberInfo { name: \"toString\"").count(),
        1,
        "{rust}"
    );
}

#[test]
fn a_dictionary_argument_and_its_empty_default() {
    let rust = emit(
        "dictionary GetRootNodeOptions { boolean composed = false; };
         interface Place : Node {
            Node getRootNode(optional GetRootNodeOptions options = {});
            undefined watch(sequence<long> ticks, optional sequence<long> more = []);
        };",
    );
    for expected in [
        "let arg0 = match glue::optional(cx, args.get(0), |cx, value| glue::any(cx, value))? { Some(value) => value, None => glue::Js(glue::object(cx).cast()) };",
        "let arg1 = glue::optional(cx, args.get(1), |cx, value| glue::sequence(cx, value, |cx, value| glue::long(cx, value)))?.unwrap_or(Vec::new());",
        "native::place::get_root_node(cx, this, arg0)",
    ] {
        assert!(rust.contains(expected), "{expected}\n{rust}");
    }
}

#[test]
fn an_iterable_interface_has_arrays_methods() {
    let rust = bindings(
        &[(
            "test.widl",
            "interface Things {
                getter Node? item(unsigned long index);
                readonly attribute unsigned long length;
                iterable<Node>;
            };",
        )],
        &Config {
            known: &[("Node", Wrapper::Node)],
            kept: &[],
        },
    )
    .expect("binds");
    has(
        &rust,
        &[
            "glue::method(scope, interface, \"item\", 1, m_item);",
            "glue::readonly_attribute(scope, interface, \"length\", a_length_get);",
            "glue::array_method(scope, templates, INTERFACE, \"entries\");",
            "glue::array_method(scope, templates, INTERFACE, \"keys\");",
            "glue::array_method(scope, templates, INTERFACE, \"values\");",
            "glue::array_method(scope, templates, INTERFACE, \"forEach\");",
            "glue::array_method(scope, templates, INTERFACE, \"@@iterator\");",
            "MemberInfo { name: \"forEach\", kind: Kind::ArrayMethod, length: 1 },",
            "MemberInfo { name: \"values\", kind: Kind::ArrayMethod, length: 0 },",
        ],
    );
    // An interface with an indexed getter iterates without saying so.
    let rust = emit("interface More { getter Node? item(unsigned long index); };");
    assert!(rust.contains("glue::array_method"), "{rust}");
    // A special operation with no name is the property handler's to
    // answer: it is bound as nothing, but still makes the interface
    // iterable. One that names properties does not.
    let rust = emit("interface Less { getter Node (unsigned long index); };");
    assert!(rust.contains("glue::array_method"), "{rust}");
    assert!(!rust.contains("glue::method("), "{rust}");
    assert!(!rust.contains("MemberInfo { name: \"\""), "{rust}");
    let rust = emit("interface Pairs { getter DOMString? (DOMString name); };");
    assert!(!rust.contains("glue::array_method"), "{rust}");
    assert!(!rust.contains("kind: Kind::"), "{rust}");
    assert!(refuses("interface Pairs { iterable<DOMString, Node>; }").contains("with 2 type(s)"),);
}

#[test]
fn an_enumeration_is_one_of_its_values() {
    let rust = bindings(
        &[(
            "test.widl",
            "enum Finish { \"keep\", \"power off\" };
             callback EventHandler = any (Event event);
             interface Thing : Node {
               undefined go(Finish how);
               attribute Finish mode;
               Finish? ask(optional Finish fallback = \"keep\");
             };
             interface Place {
               readonly attribute Navigator navigator;
               Event take(Event event);
               readonly attribute EventHandler onload;
             };",
        )],
        &Config {
            known: &[
                ("Node", Wrapper::Node),
                ("Navigator", Wrapper::Kept),
                ("Event", Wrapper::Event),
            ],
            kept: &[],
        },
    )
    .expect("binds");
    has(
        &rust,
        &[
            "let arg0 = glue::enumeration(cx, args.get(0), &[\"keep\", \"power off\"], \"Finish\", glue::Of::argument(\"go\", \"Thing\", 1))?;",
            "let value = glue::enumeration(cx, args.get(0), &[\"keep\", \"power off\"], \"Finish\", glue::Of::setter(\"mode\", \"Thing\"))?;",
            "native::thing::set_mode(cx, this, value)",
            "|cx, this| -> Result<Option<String>, Thrown> {",
            "let arg0 = glue::optional(cx, args.get(0), |cx, value| glue::enumeration(cx, value, &[\"keep\", \"power off\"], \"Finish\", glue::Of::argument(\"ask\", \"Thing\", 1)))?.unwrap_or(\"keep\".to_owned());",
            // An object the realm keeps goes both ways as it is; an event
            // by its key.
            "native::place::get_navigator(cx, this)",
            "|cx, this| -> Result<Js<'s>, Thrown> {",
            "let arg0 = glue::event_of(cx, args.get(0), Interface::Event, glue::Of::argument(\"take\", \"Place\", 1))?;",
            "|cx, this| -> Result<EventKey, Thrown> {",
            // A callback type is what the native function reads itself.
            "|cx, this| -> Result<Js<'s>, Thrown> {",
        ],
    );
}

const EVENTS_IDL: &str = r#"interface EventTarget {
               undefined addEventListener(DOMString type, EventListener? callback, optional (AddEventListenerOptions or boolean) options = {});
               boolean dispatchEvent(Event event);
             };
             callback interface EventListener { undefined handleEvent(Event event); };
             dictionary EventInit { boolean bubbles = false; };
             dictionary MouseEventInit : EventInit { long clientX = 0; };
             dictionary AddEventListenerOptions : EventListenerOptions { boolean once = false; };
             interface Event {
               constructor(DOMString type, optional EventInit eventInitDict = {});
               const unsigned short NONE = 0;
               readonly attribute DOMString type;
               readonly attribute EventTarget? target;
             };
             interface MouseEvent : Event {
               constructor(DOMString type, optional MouseEventInit eventInitDict = {});
               readonly attribute EventTarget? relatedTarget;
             };"#;

#[test]
fn events_and_event_targets_bind() {
    let config = Config {
        known: &[("EventTarget", Wrapper::Target), ("Event", Wrapper::Event)],
        kept: &[],
    };
    let rust = bindings(&[("test.widl", EVENTS_IDL)], &config).expect("binds");
    has(
        &rust,
        &[
            // `EventTarget`'s members answer for a node, the window, or what a script made as a
            // target: the receiver says which.
            "glue::made_target_method(scope, &args, &mut rv, \"dispatchEvent\", |cx, this| -> Result<bool, Thrown> {",
            "glue::open_method(scope, interface, \"dispatchEvent\", 1, m_dispatch_event);",
            "let arg0 = glue::event_of(cx, args.get(0), Interface::Event, glue::Of::argument(\"dispatchEvent\", \"EventTarget\", 1))?;",
            "native::event_target::dispatch_event(cx, this, arg0)",
            // A listener, and the options, are what the native function reads itself: a
            // callback interface's type goes through as it is.
            "let arg1 = glue::nullable(cx, args.get(1), |cx, value| glue::any(cx, value))?;",
            "let arg2 = match glue::optional(cx, args.get(2), |cx, value| glue::any(cx, value))? { Some(value) => value, None => glue::Js(glue::object(cx).cast()) };",
            // An event's members answer for the event it was called on.
            "glue::event_method(scope, &args, &mut rv, |cx, this| -> Result<String, Thrown> {",
            "native::event::get_type(cx, this)",
            "|cx, this| -> Result<Js<'s>, Thrown> {",
            "native::mouse_event::get_related_target(cx, this)",
            // A constructor makes the object under construction wrap the event.
            "glue::construct_event(scope, &args, &mut rv, INTERFACE, |cx| -> Result<NodeKey, Thrown> {",
            "native::event::construct(cx, arg0, arg1)",
            "native::mouse_event::construct(cx, arg0, arg1)",
            "Interface::MouseEvent => Some((mouse_event::c_mouse_event.map_fn_to(), 1)),",
        ],
    );
    // A constant is on every interface that inherits it.
    assert_eq!(
        rust.matches("glue::constant(scope, interface, \"NONE\", 0);")
            .count(),
        2
    );
    // A callback interface is a type, not a thing scripts reach.
    assert!(!rust.contains("pub mod event_listener"), "{rust}");
    assert!(!rust.contains("Interface::EventListener"), "{rust}");
    // Nothing wraps an event target a script would make, so there is no
    // constructor to bind.
    let refused = bindings(
        &[("test.widl", "interface EventTarget { constructor(); };")],
        &config,
    )
    .unwrap_err()
    .0;
    assert!(
        refused.contains("EventTarget: an interface whose members answer for an event target cannot have a constructor"),
        "{refused}"
    );
}

#[test]
fn sequences_cross_both_ways() {
    let rust = emit(
        "interface Thing : Node {
            sequence<DOMString> names();
            sequence<Node?> children();
            undefined take(sequence<unsigned long> counts, sequence<sequence<DOMString>> rows);
            sequence<(DOMString or long)> mixed();
        };",
    );
    has(
        &rust,
        &[
            "|cx, this| -> Result<Vec<String>, Thrown> {",
            "|cx, this| -> Result<Vec<Option<NodeKey>>, Thrown> {",
        ],
    );
    has(
        &rust,
        &[
            "let arg0 = glue::sequence(cx, args.get(0), |cx, value| glue::unsigned_long(cx, value))?;",
            "let arg1 = glue::sequence(cx, args.get(1), |cx, value| glue::sequence(cx, value, |cx, value| glue::dom_string(cx, value)))?;",
            "|cx, this| -> Result<Js<'s>, Thrown> {",
        ],
    );
    assert!(!rust.contains("sequence<Node?> children"), "{rust}");
}

#[test]
fn an_integer_literal_can_default_a_float() {
    let rust = emit(
        "interface Box { constructor(optional unrestricted double x = 0, optional float scale = 1); };",
    );
    has(
        &rust,
        &[
            "glue::optional(cx, args.get(0), |cx, value| glue::unrestricted_double(cx, value))?.unwrap_or(0.0);",
            "glue::optional(cx, args.get(1), |cx, value| glue::float(cx, value))?.unwrap_or(1.0);",
            "native::box_::construct(cx, arg0, arg1)",
        ],
    );
}

#[test]
fn overloads_take_their_number_of_arguments() {
    let rust = emit(
        "interface Thing : Node {
            Node pick(Node a);
            Node pick(Node a, Node b);
            undefined pass(long a, optional long b, optional long c);
            undefined pass(long a, long b, long c, long d);
        };",
    );
    has(
        &rust,
        &[
            "match glue::given(&args) {",
            "1 => {",
            "let arg0 = glue::node_of(cx, args.get(0), Interface::Node, glue::Of::argument(\"pick\", \"Thing\", 1))?;",
            "native::thing::pick_1(cx, this, arg0)",
            "native::thing::pick_2(cx, this, arg0, arg1)",
            "1..=3 => {",
            "4 => {",
            "given => Err(glue::missing(cx, \"pass\", \"Thing\", 1, given)),",
            "MemberInfo { name: \"pick\", kind: Kind::Method, length: 1 },",
            "MemberInfo { name: \"pass\", kind: Kind::Method, length: 1 },",
        ],
    );
    assert_eq!(rust.matches("fn m_pick<").count(), 1, "{rust}");
}

#[test]
fn what_cannot_be_bound_says_why() {
    let cases: [(&str, &str); 11] = [
        (
            "interface Thing : Node { undefined go([EnforceRange, Clamp] long a); };",
            "Thing.go: it is both `[EnforceRange]` and `[Clamp]`",
        ),
        (
            "interface Thing : Node { undefined go([Clamp] double a); };",
            "Thing.go: only an integer can be `[EnforceRange]` or `[Clamp]`",
        ),
        (
            "interface Thing : Node { undefined go(optional long a = \"x\"); };",
            "a default value of `\"x\"` does not suit a `i32`",
        ),
        (
            "interface Thing : Node { iterable<DOMString, Node>; };",
            "Thing: `iterable` with 2 type(s) cannot be bound so far",
        ),
        (
            "interface Thing : Node { [LegacyNullToEmptyString] attribute unsigned long count; };",
            "Thing.count: only a string can have `null` mean the empty string",
        ),
        (
            "interface Thing : Node { undefined go(); DOMString go(optional long a); };",
            "Thing.go: overloads that take the same number of arguments cannot be told apart so far",
        ),
        (
            "interface Thing : Node { Node pick(Node a); undefined pick(Node a, Node b); };",
            "Thing.pick: overloads that return different types cannot be bound so far",
        ),
        (
            "interface Thing : Node { attribute EventTarget boss; };",
            "Thing.boss: a result of type `EventTarget` cannot be converted so far",
        ),
        (
            "interface Thing : Node { undefined go(Mystery it); };",
            "Thing.go: an argument of type `Mystery` cannot be converted so far",
        ),
        (
            "interface Place { constructor(); constructor(USVString spec); };",
            "Place: constructors that take different numbers of arguments cannot be told apart so far",
        ),
        (
            "interface Place { stringifier attribute Node boss; };",
            "Place.boss: a stringifier attribute must be of a type the generator converts so far",
        ),
    ];
    for (idl, expected) in cases {
        let error = refuses(idl);
        assert!(error.contains(expected), "{idl}\n{error}");
    }
}

#[test]
fn an_interface_with_nothing_behind_its_name_is_refused() {
    let error = bindings(
        &[("a.widl", "interface Thing : Mystery {};")],
        &Config {
            known: &[],
            kept: &[],
        },
    )
    .unwrap_err();
    assert_eq!(
        error.0,
        "nothing says what wraps `Mystery`: describe it, or list it in `Config::known`"
    );
    let error = bindings(
        &[
            ("a.widl", "interface Thing : Other {}"),
            ("b.widl", "interface Other : Thing {}"),
        ],
        &Config {
            known: &[],
            kept: &[],
        },
    )
    .unwrap_err();
    assert!(error.0.contains("is its own ancestor"), "{error}");
    // An interface with no parent is a platform object unless told otherwise.
    let rust = bindings(
        &[("a.widl", "interface Thing {};")],
        &Config {
            known: &[],
            kept: &[],
        },
    )
    .expect("binds");
    assert!(
        rust.contains("pub const PARENT: Option<&str> = None;"),
        "{rust}"
    );
}
