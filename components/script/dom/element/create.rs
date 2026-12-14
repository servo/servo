/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use html5ever::{LocalName, Prefix, QualName, local_name, ns};
use js::context::JSContext;
use js::rust::HandleObject;
use servo_config::pref;

use crate::dom::bindings::error::{report_pending_exception, throw_dom_exception};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::customelementregistry::{
    CustomElementRegistry, CustomElementState, is_valid_custom_element_name, upgrade_element,
};
use crate::dom::document::Document;
use crate::dom::element::{CustomElementCreationMode, Element, ElementCreator};
use crate::dom::globalscope::GlobalScope;
use crate::dom::html::form_controls::htmlinputelement::HTMLInputElement;
use crate::dom::html::htmlanchorelement::HTMLAnchorElement;
use crate::dom::html::htmlareaelement::HTMLAreaElement;
use crate::dom::html::htmlaudioelement::HTMLAudioElement;
use crate::dom::html::htmlbaseelement::HTMLBaseElement;
use crate::dom::html::htmlbodyelement::HTMLBodyElement;
use crate::dom::html::htmlbrelement::HTMLBRElement;
use crate::dom::html::htmlbuttonelement::HTMLButtonElement;
use crate::dom::html::htmlcanvaselement::HTMLCanvasElement;
use crate::dom::html::htmldataelement::HTMLDataElement;
use crate::dom::html::htmldatalistelement::HTMLDataListElement;
use crate::dom::html::htmldetailselement::HTMLDetailsElement;
use crate::dom::html::htmldialogelement::HTMLDialogElement;
use crate::dom::html::htmldirectoryelement::HTMLDirectoryElement;
use crate::dom::html::htmldivelement::HTMLDivElement;
use crate::dom::html::htmldlistelement::HTMLDListElement;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlembedelement::HTMLEmbedElement;
use crate::dom::html::htmlfieldsetelement::HTMLFieldSetElement;
use crate::dom::html::htmlfontelement::HTMLFontElement;
use crate::dom::html::htmlformelement::HTMLFormElement;
use crate::dom::html::htmlframeelement::HTMLFrameElement;
use crate::dom::html::htmlframesetelement::HTMLFrameSetElement;
use crate::dom::html::htmlheadelement::HTMLHeadElement;
use crate::dom::html::htmlheadingelement::{HTMLHeadingElement, HeadingLevel};
use crate::dom::html::htmlhrelement::HTMLHRElement;
use crate::dom::html::htmlhtmlelement::HTMLHtmlElement;
use crate::dom::html::htmliframeelement::HTMLIFrameElement;
use crate::dom::html::htmlimageelement::HTMLImageElement;
use crate::dom::html::htmllabelelement::HTMLLabelElement;
use crate::dom::html::htmllegendelement::HTMLLegendElement;
use crate::dom::html::htmllielement::HTMLLIElement;
use crate::dom::html::htmllinkelement::HTMLLinkElement;
use crate::dom::html::htmlmapelement::HTMLMapElement;
use crate::dom::html::htmlmenuelement::HTMLMenuElement;
use crate::dom::html::htmlmetaelement::HTMLMetaElement;
use crate::dom::html::htmlmeterelement::HTMLMeterElement;
use crate::dom::html::htmlmodelement::HTMLModElement;
use crate::dom::html::htmlobjectelement::HTMLObjectElement;
use crate::dom::html::htmlolistelement::HTMLOListElement;
use crate::dom::html::htmloptgroupelement::HTMLOptGroupElement;
use crate::dom::html::htmloptionelement::HTMLOptionElement;
use crate::dom::html::htmloutputelement::HTMLOutputElement;
use crate::dom::html::htmlparagraphelement::HTMLParagraphElement;
use crate::dom::html::htmlparamelement::HTMLParamElement;
use crate::dom::html::htmlpictureelement::HTMLPictureElement;
use crate::dom::html::htmlpreelement::HTMLPreElement;
use crate::dom::html::htmlprogresselement::HTMLProgressElement;
use crate::dom::html::htmlquoteelement::HTMLQuoteElement;
use crate::dom::html::htmlscriptelement::HTMLScriptElement;
use crate::dom::html::htmlselectelement::HTMLSelectElement;
use crate::dom::html::htmlslotelement::HTMLSlotElement;
use crate::dom::html::htmlsourceelement::HTMLSourceElement;
use crate::dom::html::htmlspanelement::HTMLSpanElement;
use crate::dom::html::htmlstyleelement::HTMLStyleElement;
use crate::dom::html::htmltablecaptionelement::HTMLTableCaptionElement;
use crate::dom::html::htmltablecellelement::HTMLTableCellElement;
use crate::dom::html::htmltablecolelement::HTMLTableColElement;
use crate::dom::html::htmltableelement::HTMLTableElement;
use crate::dom::html::htmltablerowelement::HTMLTableRowElement;
use crate::dom::html::htmltablesectionelement::HTMLTableSectionElement;
use crate::dom::html::htmltemplateelement::HTMLTemplateElement;
use crate::dom::html::htmltextareaelement::HTMLTextAreaElement;
use crate::dom::html::htmltimeelement::HTMLTimeElement;
use crate::dom::html::htmltitleelement::HTMLTitleElement;
use crate::dom::html::htmltrackelement::HTMLTrackElement;
use crate::dom::html::htmlulistelement::HTMLUListElement;
use crate::dom::html::htmlunknownelement::HTMLUnknownElement;
use crate::dom::html::htmlvideoelement::HTMLVideoElement;
use crate::dom::htmlmarqueeelement::HTMLMarqueeElement;
use crate::dom::mathml::mathmlanchorelement::MathMLAnchorElement;
use crate::dom::mathml::mathmlelement::MathMLElement;
use crate::dom::svg::svgaelement::SVGAElement;
use crate::dom::svg::svgcircleelement::SVGCircleElement;
use crate::dom::svg::svgdefselement::SVGDefsElement;
use crate::dom::svg::svgelement::SVGElement;
use crate::dom::svg::svgellipseelement::SVGEllipseElement;
use crate::dom::svg::svggelement::SVGGElement;
use crate::dom::svg::svgimageelement::SVGImageElement;
use crate::dom::svg::svglineargradientelement::SVGLinearGradientElement;
use crate::dom::svg::svglineelement::SVGLineElement;
use crate::dom::svg::svgpathelement::SVGPathElement;
use crate::dom::svg::svgpatternelement::SVGPatternElement;
use crate::dom::svg::svgpolygonelement::SVGPolygonElement;
use crate::dom::svg::svgpolylineelement::SVGPolylineElement;
use crate::dom::svg::svgradialgradientelement::SVGRadialGradientElement;
use crate::dom::svg::svgrectelement::SVGRectElement;
use crate::dom::svg::svgstopelement::SVGStopElement;
use crate::dom::svg::svgsvgelement::SVGSVGElement;
use crate::dom::svg::svgsymbolelement::SVGSymbolElement;
use crate::dom::svg::svgtextelement::SVGTextElement;
use crate::dom::svg::svgtspanelement::SVGTSpanElement;
use crate::dom::svg::svguseelement::SVGUseElement;
use crate::event_loop::script_thread::ScriptThread;
use crate::realms::enter_auto_realm;

fn create_svg_element(
    cx: &mut JSContext,
    name: QualName,
    prefix: Option<Prefix>,
    document: &Document,
    proto: Option<HandleObject>,
) -> DomRoot<Element> {
    assert_eq!(name.ns, ns!(svg));

    macro_rules! make(
        ($ctor:ident) => ({
            let obj = $ctor::new(cx, name.local, prefix, document, proto);
            DomRoot::upcast(obj)
        });
    );

    match name.local {
        local_name!("a") => make!(SVGAElement),
        local_name!("circle") => make!(SVGCircleElement),
        local_name!("defs") => make!(SVGDefsElement),
        local_name!("ellipse") => make!(SVGEllipseElement),
        local_name!("g") => make!(SVGGElement),
        local_name!("image") => make!(SVGImageElement),
        local_name!("line") => make!(SVGLineElement),
        local_name!("linearGradient") => make!(SVGLinearGradientElement),
        local_name!("path") => make!(SVGPathElement),
        local_name!("pattern") => make!(SVGPatternElement),
        local_name!("polygon") => make!(SVGPolygonElement),
        local_name!("polyline") => make!(SVGPolylineElement),
        local_name!("radialGradient") => make!(SVGRadialGradientElement),
        local_name!("stop") => make!(SVGStopElement),
        local_name!("rect") => make!(SVGRectElement),
        local_name!("svg") => make!(SVGSVGElement),
        local_name!("symbol") => make!(SVGSymbolElement),
        local_name!("text") => make!(SVGTextElement),
        local_name!("tspan") => make!(SVGTSpanElement),
        local_name!("use") => make!(SVGUseElement),
        _ => make!(SVGElement),
    }
}

fn create_mathml_element(
    cx: &mut JSContext,
    name: QualName,
    prefix: Option<Prefix>,
    document: &Document,
    proto: Option<HandleObject>,
) -> DomRoot<Element> {
    assert_eq!(name.ns, ns!(mathml));

    macro_rules! make(
        ($ctor:ident) => ({
            let obj = $ctor::new(cx, name.local, prefix, document, proto);
            DomRoot::upcast(obj)
        });
    );

    if pref!(mathml_core_enabled) {
        match name.local {
            local_name!("a") => make!(MathMLAnchorElement),
            _ => make!(MathMLElement),
        }
    } else {
        Element::new(cx, name.local, name.ns, prefix, document, proto)
    }
}

/// <https://dom.spec.whatwg.org/#concept-create-element>
#[expect(clippy::too_many_arguments)]
fn create_html_element(
    cx: &mut JSContext,
    name: QualName,
    prefix: Option<Prefix>,
    is: Option<LocalName>,
    document: &Document,
    creator: ElementCreator,
    mode: CustomElementCreationMode,
    proto: Option<HandleObject>,
) -> DomRoot<Element> {
    assert_eq!(name.ns, ns!(html));

    // Step 2. If registry is "default", then set registry
    // to the result of looking up a custom element registry given document.
    // TODO: We don't pass in any other value than "default" atm
    let registry = CustomElementRegistry::lookup_a_custom_element_registry(document.upcast());

    // Step 3. Let definition be the result of looking up a custom element
    // definition given registry, namespace, localName, and is.
    let definition = CustomElementRegistry::lookup_custom_element_definition(
        registry.as_deref(),
        &name.ns,
        &name.local,
        is.as_ref(),
    );

    // Step 4. If definition is non-null...
    if let Some(definition) = definition {
        // ...and definition’s name is not equal to its local name
        // (i.e., definition represents a customized built-in element):
        if !definition.is_autonomous() {
            // Step 4.1. Let interface be the element interface for localName and the HTML namespace.
            // Step 4.2. Set result to the result of creating an element internal given document,
            // interface, localName, the HTML namespace, prefix, "undefined", is, and registry.
            let element = create_native_html_element(cx, name, prefix, document, creator, proto);
            element.set_is(definition.name.clone(), cx.no_gc());
            element.set_custom_element_state(CustomElementState::Undefined, cx.no_gc());
            element.set_custom_element_registry(registry.as_deref(), cx.no_gc());

            match mode {
                // Step 4.3. If synchronousCustomElements is true, then run this step while catching any exceptions:
                CustomElementCreationMode::Synchronous => {
                    // Step 4.3.1. Upgrade result using definition.
                    upgrade_element(cx, definition, &element);
                    // TODO: "If this step threw an exception exception:" steps.
                },
                // Step 4.4. Otherwise, enqueue a custom element upgrade reaction given result and definition.
                CustomElementCreationMode::Asynchronous => {
                    ScriptThread::enqueue_upgrade_reaction(cx, &element, definition)
                },
            }
            return element;
        } else {
            // Step 5. Otherwise, if definition is non-null:
            match mode {
                // Step 5.1. If synchronousCustomElements is true, then run these
                // steps while catching any exceptions:
                CustomElementCreationMode::Synchronous => {
                    let local_name = name.local;
                    // TODO(jdm) Pass proto to create_element?
                    // Steps 4.1.1-4.1.11
                    return match definition.create_element(
                        cx,
                        document,
                        prefix.clone(),
                        registry.as_deref(),
                    ) {
                        Ok(element) => {
                            element.set_custom_element_definition(definition.clone(), cx.no_gc());
                            element
                        },
                        Err(error) => {
                            // If any of these steps threw an exception exception:
                            let global =
                                GlobalScope::current().unwrap_or_else(|| document.global());

                            let mut realm = enter_auto_realm(cx, &*global);
                            let cx = &mut realm.current_realm();

                            // Substep 1. Report exception for definition’s constructor’s corresponding
                            // JavaScript object’s associated realm’s global object.
                            throw_dom_exception(cx, &global, error);
                            report_pending_exception(cx);

                            // Substep 2. Set result to the result of creating an element internal given document,
                            // HTMLUnknownElement, localName, the HTML namespace, prefix, "failed", null, and registry.
                            let element = DomRoot::upcast::<Element>(HTMLUnknownElement::new(
                                cx, local_name, prefix, document, proto,
                            ));
                            element
                                .set_custom_element_state(CustomElementState::Failed, cx.no_gc());
                            element.set_custom_element_registry(registry.as_deref(), cx.no_gc());
                            element
                        },
                    };
                },
                // Step 4.2. Otherwise:
                CustomElementCreationMode::Asynchronous => {
                    // Step 4.2.1. Set result to a new element that implements the HTMLElement interface,
                    // with no attributes, namespace set to the HTML namespace, namespace prefix set to
                    // prefix, local name set to localName, custom element state set to "undefined",
                    // custom element definition set to null, is value set to null, and node document
                    // set to document.
                    let result = DomRoot::upcast::<Element>(HTMLElement::new(
                        cx, name.local, prefix, document, proto,
                    ));
                    result.set_custom_element_state(CustomElementState::Undefined, cx.no_gc());
                    result.set_custom_element_registry(registry.as_deref(), cx.no_gc());
                    // Step 4.2.2. Enqueue a custom element upgrade reaction given result and definition.
                    ScriptThread::enqueue_upgrade_reaction(cx, &result, definition);
                    return result;
                },
            }
        }
    }

    // Step 5. Otherwise:
    // Step 5.1. Let interface be the element interface for localName and namespace.
    // Step 5.2. Set result to a new element that implements interface, with no attributes,
    // namespace set to namespace, namespace prefix set to prefix, local name set to localName,
    // custom element state set to "uncustomized", custom element definition set to null,
    // is value set to is, and node document set to document.
    let result = create_native_html_element(cx, name.clone(), prefix, document, creator, proto);
    // Step 5.3. If namespace is the HTML namespace, and either localName is a valid custom element name or
    // is is non-null, then set result’s custom element state to "undefined".
    match is {
        Some(is) => {
            result.set_is(is, cx.no_gc());
            result.set_custom_element_state(CustomElementState::Undefined, cx.no_gc());
            result.set_custom_element_registry(registry.as_deref(), cx.no_gc());
        },
        None => {
            if is_valid_custom_element_name(&name.local) {
                result.set_custom_element_state(CustomElementState::Undefined, cx.no_gc());
                result.set_custom_element_registry(registry.as_deref(), cx.no_gc());
            } else {
                // Note: This is a performance optimization. See the doc comment of the method for
                // more information.
                result.set_initial_custom_element_state_to_uncustomized();
            }
        },
    };

    // Step 6. Return result.
    result
}

pub(crate) fn create_native_html_element(
    cx: &mut JSContext,
    name: QualName,
    prefix: Option<Prefix>,
    document: &Document,
    creator: ElementCreator,
    proto: Option<HandleObject>,
) -> DomRoot<Element> {
    assert_eq!(name.ns, ns!(html));

    macro_rules! make(
        ($ctor:ident) => ({
            let obj = $ctor::new(cx, name.local, prefix, document, proto);
            DomRoot::upcast(obj)
        });
        ($ctor:ident, $($arg:expr),+) => ({
            let obj = $ctor::new(cx, name.local, prefix, document, proto, $($arg),+);
            DomRoot::upcast(obj)
        })
    );

    // This is a big match, and the IDs for inline-interned atoms are not very structured.
    // Perhaps we should build a perfect hash from those IDs instead.
    // https://html.spec.whatwg.org/multipage/#elements-in-the-dom
    match name.local {
        local_name!("a") => make!(HTMLAnchorElement),
        local_name!("abbr") => make!(HTMLElement),
        local_name!("acronym") => make!(HTMLElement),
        local_name!("address") => make!(HTMLElement),
        local_name!("area") => make!(HTMLAreaElement),
        local_name!("article") => make!(HTMLElement),
        local_name!("aside") => make!(HTMLElement),
        local_name!("audio") => make!(HTMLAudioElement),
        local_name!("b") => make!(HTMLElement),
        local_name!("base") => make!(HTMLBaseElement),
        local_name!("bdi") => make!(HTMLElement),
        local_name!("bdo") => make!(HTMLElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:bgsound
        local_name!("bgsound") => make!(HTMLUnknownElement),
        local_name!("big") => make!(HTMLElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:blink
        local_name!("blink") => make!(HTMLUnknownElement),
        // https://html.spec.whatwg.org/multipage/#the-blockquote-element
        local_name!("blockquote") => make!(HTMLQuoteElement),
        local_name!("body") => make!(HTMLBodyElement),
        local_name!("br") => make!(HTMLBRElement),
        local_name!("button") => make!(HTMLButtonElement),
        local_name!("canvas") => make!(HTMLCanvasElement),
        local_name!("caption") => make!(HTMLTableCaptionElement),
        local_name!("center") => make!(HTMLElement),
        local_name!("cite") => make!(HTMLElement),
        local_name!("code") => make!(HTMLElement),
        local_name!("col") => make!(HTMLTableColElement),
        local_name!("colgroup") => make!(HTMLTableColElement),
        local_name!("data") => make!(HTMLDataElement),
        local_name!("datalist") => make!(HTMLDataListElement),
        local_name!("dd") => make!(HTMLElement),
        local_name!("del") => make!(HTMLModElement),
        local_name!("details") => make!(HTMLDetailsElement),
        local_name!("dfn") => make!(HTMLElement),
        local_name!("dialog") => make!(HTMLDialogElement),
        local_name!("dir") => make!(HTMLDirectoryElement),
        local_name!("div") => make!(HTMLDivElement),
        local_name!("dl") => make!(HTMLDListElement),
        local_name!("dt") => make!(HTMLElement),
        local_name!("em") => make!(HTMLElement),
        local_name!("embed") => make!(HTMLEmbedElement),
        local_name!("fieldset") => make!(HTMLFieldSetElement),
        local_name!("figcaption") => make!(HTMLElement),
        local_name!("figure") => make!(HTMLElement),
        local_name!("font") => make!(HTMLFontElement),
        local_name!("footer") => make!(HTMLElement),
        local_name!("form") => make!(HTMLFormElement),
        local_name!("frame") => make!(HTMLFrameElement),
        local_name!("frameset") => make!(HTMLFrameSetElement),
        local_name!("h1") => make!(HTMLHeadingElement, HeadingLevel::Heading1),
        local_name!("h2") => make!(HTMLHeadingElement, HeadingLevel::Heading2),
        local_name!("h3") => make!(HTMLHeadingElement, HeadingLevel::Heading3),
        local_name!("h4") => make!(HTMLHeadingElement, HeadingLevel::Heading4),
        local_name!("h5") => make!(HTMLHeadingElement, HeadingLevel::Heading5),
        local_name!("h6") => make!(HTMLHeadingElement, HeadingLevel::Heading6),
        local_name!("head") => make!(HTMLHeadElement),
        local_name!("header") => make!(HTMLElement),
        local_name!("hgroup") => make!(HTMLElement),
        local_name!("hr") => make!(HTMLHRElement),
        local_name!("html") => make!(HTMLHtmlElement),
        local_name!("i") => make!(HTMLElement),
        local_name!("iframe") => make!(HTMLIFrameElement),
        local_name!("img") => make!(HTMLImageElement, creator),
        local_name!("input") => make!(HTMLInputElement),
        local_name!("ins") => make!(HTMLModElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:isindex-2
        local_name!("isindex") => make!(HTMLUnknownElement),
        local_name!("kbd") => make!(HTMLElement),
        // https://html.spec.whatwg.org/multipage/#keygen
        local_name!("keygen") => make!(HTMLUnknownElement),
        local_name!("label") => make!(HTMLLabelElement),
        local_name!("legend") => make!(HTMLLegendElement),
        local_name!("li") => make!(HTMLLIElement),
        local_name!("link") => make!(HTMLLinkElement, creator),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:listing
        local_name!("listing") => make!(HTMLPreElement),
        local_name!("main") => make!(HTMLElement),
        local_name!("map") => make!(HTMLMapElement),
        local_name!("mark") => make!(HTMLElement),
        local_name!("marquee") => make!(HTMLMarqueeElement),
        local_name!("menu") => make!(HTMLMenuElement),
        local_name!("meta") => make!(HTMLMetaElement),
        local_name!("meter") => make!(HTMLMeterElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:multicol
        local_name!("multicol") => make!(HTMLUnknownElement),
        local_name!("nav") => make!(HTMLElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:nextid
        local_name!("nextid") => make!(HTMLUnknownElement),
        local_name!("nobr") => make!(HTMLElement),
        local_name!("noframes") => make!(HTMLElement),
        local_name!("noscript") => make!(HTMLElement),
        local_name!("object") => make!(HTMLObjectElement),
        local_name!("ol") => make!(HTMLOListElement),
        local_name!("optgroup") => make!(HTMLOptGroupElement),
        local_name!("option") => make!(HTMLOptionElement),
        local_name!("output") => make!(HTMLOutputElement),
        local_name!("p") => make!(HTMLParagraphElement),
        local_name!("param") => make!(HTMLParamElement),
        local_name!("picture") => make!(HTMLPictureElement),
        local_name!("plaintext") => make!(HTMLPreElement),
        local_name!("pre") => make!(HTMLPreElement),
        local_name!("progress") => make!(HTMLProgressElement),
        local_name!("q") => make!(HTMLQuoteElement),
        local_name!("rp") => make!(HTMLElement),
        local_name!("rt") => make!(HTMLElement),
        local_name!("ruby") => make!(HTMLElement),
        local_name!("s") => make!(HTMLElement),
        local_name!("samp") => make!(HTMLElement),
        local_name!("script") => make!(HTMLScriptElement, creator),
        local_name!("section") => make!(HTMLElement),
        local_name!("select") => make!(HTMLSelectElement),
        local_name!("slot") => make!(HTMLSlotElement),
        local_name!("small") => make!(HTMLElement),
        local_name!("source") => make!(HTMLSourceElement),
        // https://html.spec.whatwg.org/multipage/#other-elements,-attributes-and-apis:spacer
        local_name!("spacer") => make!(HTMLUnknownElement),
        local_name!("span") => make!(HTMLSpanElement),
        local_name!("strike") => make!(HTMLElement),
        local_name!("strong") => make!(HTMLElement),
        local_name!("style") => make!(HTMLStyleElement, creator),
        local_name!("sub") => make!(HTMLElement),
        local_name!("summary") => make!(HTMLElement),
        local_name!("sup") => make!(HTMLElement),
        local_name!("table") => make!(HTMLTableElement),
        local_name!("tbody") => make!(HTMLTableSectionElement),
        local_name!("td") => make!(HTMLTableCellElement),
        local_name!("template") => make!(HTMLTemplateElement),
        local_name!("textarea") => make!(HTMLTextAreaElement),
        // https://html.spec.whatwg.org/multipage/#the-tfoot-element:concept-element-dom
        local_name!("tfoot") => make!(HTMLTableSectionElement),
        local_name!("th") => make!(HTMLTableCellElement),
        // https://html.spec.whatwg.org/multipage/#the-thead-element:concept-element-dom
        local_name!("thead") => make!(HTMLTableSectionElement),
        local_name!("time") => make!(HTMLTimeElement),
        local_name!("title") => make!(HTMLTitleElement, creator),
        local_name!("tr") => make!(HTMLTableRowElement),
        local_name!("tt") => make!(HTMLElement),
        local_name!("track") => make!(HTMLTrackElement),
        local_name!("u") => make!(HTMLElement),
        local_name!("ul") => make!(HTMLUListElement),
        local_name!("var") => make!(HTMLElement),
        local_name!("video") => make!(HTMLVideoElement),
        local_name!("wbr") => make!(HTMLElement),
        local_name!("xmp") => make!(HTMLPreElement),
        _ if is_valid_custom_element_name(&name.local) => make!(HTMLElement),
        _ => make!(HTMLUnknownElement),
    }
}

pub(crate) fn create_element(
    cx: &mut JSContext,
    name: QualName,
    is: Option<LocalName>,
    document: &Document,
    creator: ElementCreator,
    mode: CustomElementCreationMode,
    proto: Option<HandleObject>,
) -> DomRoot<Element> {
    let prefix = name.prefix.clone();
    match name.ns {
        ns!(html) => create_html_element(cx, name, prefix, is, document, creator, mode, proto),
        ns!(svg) => create_svg_element(cx, name, prefix, document, proto),
        ns!(mathml) => create_mathml_element(cx, name, prefix, document, proto),
        _ => Element::new(cx, name.local, name.ns, prefix, document, proto),
    }
}
