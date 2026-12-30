//! Time zones are the process's, so this has a process of its own.
use std::sync::mpsc;
use stint_js::{Engine, JsValue};

const NOW: &str =
    "[new Date(0).getHours(), new Intl.DateTimeFormat().resolvedOptions().timeZone].join()";

/// An engine on a thread of its own, told a time zone, or nothing, and then
/// asked what it is in.
fn engine() -> impl Fn(Option<Option<&'static str>>) -> String {
    let (ask, asked) = mpsc::channel::<Option<Option<&'static str>>>();
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let mut engine = Engine::new(&Default::default());
        let context = engine.create_context(None);
        while let Ok(zone) = asked.recv() {
            if let Some(zone) = zone {
                assert!(engine.set_timezone(zone));
            }
            let read = match context.eval(&mut engine, NOW, "zone").unwrap() {
                JsValue::String(text) => text.to_string(),
                other => panic!("{other:?}"),
            };
            tell.send(read).unwrap();
        }
    });
    move |zone| {
        ask.send(zone).unwrap();
        told.recv().unwrap()
    }
}

#[test]
fn dates_are_in_the_time_zone_they_are_told() {
    let (one, two) = (engine(), engine());
    assert!(stint_js::set_timezone("Europe/Paris"));
    assert!(!stint_js::set_timezone("Nowhere/None"));
    assert_eq!(two(None), "1,Europe/Paris");
    assert_eq!(one(Some(Some("Asia/Tokyo"))), "9,Asia/Tokyo");
    // `Date` stays with its engine; `Intl` is the process's.
    assert!(two(None).starts_with("1,"));
    assert_eq!(two(Some(Some("America/New_York"))), "19,America/New_York");
    assert!(one(None).starts_with("9,"));
    assert_eq!(two(Some(None)), "1,Europe/Paris");
}
