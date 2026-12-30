//! What an element says it is. The elements share one interface here, but
//! each reports the interface the HTML Standard gives its tag, as
//! `Object.prototype.toString` and `Symbol.toStringTag` do: a `div` is a
//! `HTMLDivElement`.

use stint_dom::HTML_NAMESPACE;
use v8::{Local, PinScope, ReturnValue, Value};

use crate::builder::Templates;
use crate::interop::{self, PropArgs};
use crate::world::Interface;

/// Put the tag's interface name on every element, as `Symbol.toStringTag`.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    tag_instance(scope, templates.instance(scope, Interface::HtmlElement));
}

/// The same, on one instance template.
pub(crate) fn tag_instance(scope: &PinScope<'_, '_, ()>, html: Local<'_, v8::ObjectTemplate>) {
    let tag = v8::Symbol::get_to_string_tag(scope).cast::<v8::Name>();
    html.set_accessor_with_configuration(
        tag,
        v8::AccessorConfiguration::new(interop::read(element_tag)).property_attribute(
            v8::PropertyAttribute::READ_ONLY | v8::PropertyAttribute::DONT_ENUM,
        ),
    );
}

/// The interface an HTML element of this tag has. `web.js` defines the
/// constructors.
fn html_interface(local: &str) -> &'static str {
    match local {
        "a" => "HTMLAnchorElement",
        "area" => "HTMLAreaElement",
        "audio" => "HTMLAudioElement",
        "base" => "HTMLBaseElement",
        "blockquote" | "q" => "HTMLQuoteElement",
        "body" => "HTMLBodyElement",
        "br" => "HTMLBRElement",
        "button" => "HTMLButtonElement",
        "canvas" => "HTMLCanvasElement",
        "caption" => "HTMLTableCaptionElement",
        "col" | "colgroup" => "HTMLTableColElement",
        "data" => "HTMLDataElement",
        "datalist" => "HTMLDataListElement",
        "del" | "ins" => "HTMLModElement",
        "details" => "HTMLDetailsElement",
        "dialog" => "HTMLDialogElement",
        "div" => "HTMLDivElement",
        "dl" => "HTMLDListElement",
        "embed" => "HTMLEmbedElement",
        "fieldset" => "HTMLFieldSetElement",
        "form" => "HTMLFormElement",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "HTMLHeadingElement",
        "head" => "HTMLHeadElement",
        "hr" => "HTMLHRElement",
        "html" => "HTMLHtmlElement",
        "iframe" => "HTMLIFrameElement",
        "img" => "HTMLImageElement",
        "input" => "HTMLInputElement",
        "label" => "HTMLLabelElement",
        "legend" => "HTMLLegendElement",
        "li" => "HTMLLIElement",
        "link" => "HTMLLinkElement",
        "map" => "HTMLMapElement",
        "menu" => "HTMLMenuElement",
        "meta" => "HTMLMetaElement",
        "meter" => "HTMLMeterElement",
        "object" => "HTMLObjectElement",
        "ol" => "HTMLOListElement",
        "optgroup" => "HTMLOptGroupElement",
        "option" => "HTMLOptionElement",
        "output" => "HTMLOutputElement",
        "p" => "HTMLParagraphElement",
        "picture" => "HTMLPictureElement",
        "pre" => "HTMLPreElement",
        "progress" => "HTMLProgressElement",
        "script" => "HTMLScriptElement",
        "select" => "HTMLSelectElement",
        "slot" => "HTMLSlotElement",
        "source" => "HTMLSourceElement",
        "span" => "HTMLSpanElement",
        "style" => "HTMLStyleElement",
        "table" => "HTMLTableElement",
        "tbody" | "tfoot" | "thead" => "HTMLTableSectionElement",
        "td" | "th" => "HTMLTableCellElement",
        "template" => "HTMLTemplateElement",
        "textarea" => "HTMLTextAreaElement",
        "time" => "HTMLTimeElement",
        "title" => "HTMLTitleElement",
        "tr" => "HTMLTableRowElement",
        "track" => "HTMLTrackElement",
        "ul" => "HTMLUListElement",
        "video" => "HTMLVideoElement",
        _ => "HTMLElement",
    }
}

/// The element's interface, as the tag says it; an element out of the
/// HTML namespace is an `Element`.
fn element_tag<'s, 'i, 'a, 'r>(
    scope: &mut PinScope<'s, 'i>,
    _name: Local<'a, v8::Name>,
    args: PropArgs<'a>,
    mut rv: ReturnValue<'r, Value>,
) {
    let scope: &PinScope<'s, '_> = scope;
    let Ok(element) = interop::holder_node(scope, args.holder()) else {
        return;
    };
    let name = interop::world(scope).with_document(|document| {
        document
            .local_name(element)
            .filter(|_| {
                document
                    .namespace(element)
                    .is_some_and(|ns| &**ns == HTML_NAMESPACE)
            })
            .map_or("HTMLElement", |local| html_interface(local))
    });
    rv.set(interop::string(scope, name));
}
