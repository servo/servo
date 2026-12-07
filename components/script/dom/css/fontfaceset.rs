/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use cssparser::{Parser, UnicodeRange};
use dom_struct::dom_struct;
use fonts::{FinishedWebFontLoad, FontFaceRuleInfo};
use js::context::JSContext;
use js::gc::Handle;
use js::jsapi::Value;
use js::realm::CurrentRealm;
use js::rust::HandleObject;
use layout_api::{QueryMsg, ReflowGoal};
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::FontFaceBinding::{
    FontFaceLoadStatus, FontFaceMethods,
};
use script_bindings::like::Setlike;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_arc::Arc as ServoArc;
use style::font_face::FamilyName;
use style::properties::shorthands::font;
use style::stylesheets::{CssRuleType, UrlExtraData};
use style::values::computed::font::{FontFamilyList, SingleFontFamily};
use style::values::specified::font as specified_font;
use style_traits::ParsingMode;
use stylo_atoms::Atom;

use crate::css::css::{parser_context_for_document, parser_context_for_worker};
use crate::dom::bindings::codegen::Bindings::FontFaceSetBinding::{
    FontFaceSetLoadStatus, FontFaceSetMethods,
};
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::{Trusted, TrustedPromise};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::css::fontfacesetloadevent::FontFaceSetLoadEvent;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::fontface::FontFace;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promise::{Promise, RootedPromise, TracedPromise};
use crate::dom::promisenativehandler::Callback;
use crate::dom::types::PromiseNativeHandler;
use crate::dom::window::Window;
use crate::dom::workerglobalscope::WorkerGlobalScope;
use crate::realms::enter_auto_realm;

/// <https://drafts.csswg.org/css-font-loading/#FontFaceSet-interface>
#[dom_struct]
pub(crate) struct FontFaceSet {
    target: EventTarget,

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-readypromise-slot>
    promise: DomRefCell<TracedPromise>,

    set_entries: DomRefCell<Vec<Dom<FontFace>>>,

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-status>
    status: Cell<FontFaceSetLoadStatus>,

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-loadingfonts-slot>
    loading_fonts: DomRefCell<Vec<Dom<FontFace>>>,

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-loadedfonts-slot>
    loaded_fonts: DomRefCell<Vec<Dom<FontFace>>>,

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-failedfonts-slot>
    failed_fonts: DomRefCell<Vec<Dom<FontFace>>>,
}

impl FontFaceSet {
    fn new_inherited(promise: &RootedPromise) -> Self {
        FontFaceSet {
            target: EventTarget::new_inherited(),
            promise: DomRefCell::new(promise.to_traced()),
            set_entries: Default::default(),
            // The specification does not define an initial value. The [[ReadyPromise]] starts
            // out pending, so start out as "loading" so that `status` is "loaded" exactly
            // when the ready promise is fulfilled.
            status: Cell::new(FontFaceSetLoadStatus::Loading),
            loading_fonts: Default::default(),
            loaded_fonts: Default::default(),
            failed_fonts: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        proto: Option<HandleObject>,
    ) -> DomRoot<Self> {
        let promise = Promise::new(cx, global);
        reflect_dom_object_with_proto(
            cx,
            Box::new(FontFaceSet::new_inherited(&promise)),
            global,
            proto,
        )
    }

    pub(super) fn handle_font_face_status_changed(&self, cx: &mut JSContext, font_face: &FontFace) {
        match font_face.Status() {
            FontFaceLoadStatus::Loading => {
                // If the FontFaceSet’s [[LoadingFonts]] list is empty, switch the FontFaceSet to loading.
                let was_empty = self.loading_fonts.borrow().is_empty();
                if was_empty {
                    self.switch_to_loading(cx);
                }
                // Append font face to the FontFaceSet’s [[LoadingFonts]] list.
                self.loading_fonts
                    .safe_borrow_mut(cx.no_gc())
                    .push(Dom::from_ref(font_face));
            },
            FontFaceLoadStatus::Loaded => {
                // Add font face to the FontFaceSet’s [[LoadedFonts]] list.
                // Remove font face from the FontFaceSet’s [[LoadingFonts]] list.
                //
                // The font may not be in [[LoadingFonts]] if it was already loaded when it was
                // added to this set, or if it was deleted from this set while loading. In those
                // cases it did not finish loading as part of this set, so it is not reported.
                if self.remove_from_loading_fonts(cx, font_face) {
                    self.loaded_fonts
                        .safe_borrow_mut(cx.no_gc())
                        .push(Dom::from_ref(font_face));
                }

                // Fonts loaded from script have a template that must be added to the font context.
                // Fonts loaded from a `@font-face` rule have already been added by the font context
                // itself, which also caused the document to be restyled.
                let global = self.global();
                if let Some((family_name, template)) = font_face.template() {
                    global
                        .font_context()
                        .add_template_to_font_context(family_name, template);
                    if let Some(window) = global.downcast::<Window>() {
                        window.Document().dirty_all_nodes(cx.no_gc());
                    }
                }
                self.maybe_switch_worker_set_to_loaded(cx);
            },
            FontFaceLoadStatus::Error => {
                // Add font face to the FontFaceSet’s [[FailedFonts]] list.
                // Remove font face from the FontFaceSet’s [[LoadingFonts]] list.
                //
                // See the comment in the `Loaded` case above for why the font may not be there.
                if self.remove_from_loading_fonts(cx, font_face) {
                    self.failed_fonts
                        .safe_borrow_mut(cx.no_gc())
                        .push(Dom::from_ref(font_face));
                }
                self.maybe_switch_worker_set_to_loaded(cx);
            },
            _ => {},
        }
    }

    /// Removes a face from the [[LoadingFonts]] list, returning true if it was in the list.
    fn remove_from_loading_fonts(&self, cx: &mut JSContext, target: &FontFace) -> bool {
        let mut loading_fonts = self.loading_fonts.safe_borrow_mut(cx.no_gc());
        let Some(index) = loading_fonts.iter().position(|face| &**face == target) else {
            return false;
        };
        loading_fonts.remove(index);
        true
    }

    /// Workers are never pending on the environment, so their font face set switches to
    /// loaded as soon as none of its fonts are loading. For documents this is done by
    /// `Document::maybe_fulfill_font_ready_promise`.
    ///
    /// <https://drafts.csswg.org/css-font-loading/#switch-the-fontfaceset-to-loaded>
    pub(crate) fn maybe_switch_worker_set_to_loaded(&self, cx: &mut JSContext) {
        if !self.global().is::<WorkerGlobalScope>() {
            return;
        }
        let any_loading = self
            .set_entries
            .borrow()
            .iter()
            .any(|font_face| font_face.Status() == FontFaceLoadStatus::Loading);
        if !any_loading {
            self.fulfill_ready_promise_if_needed(cx);
        }
    }

    /// Fulfill the font ready promise, returning true if it was not already fulfilled beforehand.
    pub(crate) fn fulfill_ready_promise_if_needed(&self, cx: &mut JSContext) -> bool {
        let promise = self.promise.borrow();
        if promise.is_fulfilled() {
            return false;
        }

        // From <https://drafts.csswg.org/css-font-loading/#switch-the-fontfaceset-to-loaded>:
        // Step 3. Set font face set’s status attribute to "loaded".
        self.status.set(FontFaceSetLoadStatus::Loaded);

        // Step 4. Fulfill font face set’s [[ReadyPromise]] attribute’s value with font face set.
        promise.resolve_native(cx, self);

        // Step 5. Queue a task to perform the following steps synchronously:
        let trusted_this = Trusted::new(self);
        self.global()
            .task_manager()
            .font_loading_task_source()
            .queue(task!(fire_font_set_loadingdone_event: move |cx| {
                let this = trusted_this.root();

                // Step 5.1. Let loaded fonts be the (possibly empty) contents of font face set’s
                // [[LoadedFonts]] slot.
                // Step 5.2. Let failed fonts be the (possibly empty) contents of font face set’s
                // [[FailedFonts]] slot.
                // Step 5.3. Reset the [[LoadedFonts]] and [[FailedFonts]] slots to empty lists.
                let loaded_fonts: Vec<DomRoot<FontFace>> = this
                    .loaded_fonts
                    .safe_borrow_mut(cx.no_gc())
                    .drain(..)
                    .map(|font_face| font_face.as_rooted())
                    .collect();
                let failed_fonts: Vec<DomRoot<FontFace>> = this
                    .failed_fonts
                    .safe_borrow_mut(cx.no_gc())
                    .drain(..)
                    .map(|font_face| font_face.as_rooted())
                    .collect();

                // Step 5.4. Fire a font load event named loadingdone at font face set with loaded fonts.
                this.fire_font_load_event(cx, Atom::from("loadingdone"), &loaded_fonts);

                // Step 5.5. If font face set’s failed fonts is non-empty, fire a font load event
                // named loadingerror at font face set with failed fonts.
                if !failed_fonts.is_empty() {
                    this.fire_font_load_event(cx, Atom::from("loadingerror"), &failed_fonts);
                }
            }));

        true
    }

    pub(crate) fn waiting_to_fullfill_promise(&self) -> bool {
        !self.promise.borrow().is_fulfilled()
    }

    fn contains_face(&self, target: &FontFace) -> bool {
        self.set_entries
            .borrow()
            .iter()
            .any(|face| &**face == target)
    }

    /// Removes a face from the set's set entries.
    fn delete_face(&self, target: &FontFace) -> bool {
        let mut set_entries = self.set_entries.borrow_mut();
        let Some(index) = set_entries.iter().position(|face| &**face == target) else {
            return false;
        };
        set_entries.remove(index);
        true
    }

    /// <https://drafts.csswg.org/css-font-loading/#switch-the-fontfaceset-to-loading>
    pub(crate) fn switch_to_loading(&self, cx: &mut JSContext) {
        // Step 1. Let font face set be the given FontFaceSet.
        // Note: This is self.

        // Step 2. Set the status attribute of font face set to "loading".
        self.status.set(FontFaceSetLoadStatus::Loading);

        // Step 3. If font face set’s [[ReadyPromise]] slot currently holds a fulfilled
        // promise, replace it with a fresh pending promise.
        if self.promise.borrow().is_fulfilled() {
            let promise = Promise::new(cx, &self.global());
            *self.promise.safe_borrow_mut(cx.no_gc()) = promise.to_traced()
        }

        // Step 4. Queue a task to fire a font load event named loading at font face set.
        let trusted_this = Trusted::new(self);
        self.global()
            .task_manager()
            .font_loading_task_source()
            .queue(task!(fire_font_set_loading_event: move |cx| {
                let this = trusted_this.root();
                this.fire_font_load_event(cx, Atom::from("loading"), &[]);
            }));
    }

    /// <https://drafts.csswg.org/css-font-loading/#fire-a-font-load-event>
    fn fire_font_load_event(
        &self,
        cx: &mut JSContext,
        event_name: Atom,
        font_faces: &[DomRoot<FontFace>],
    ) {
        // The fontfaces attribute is initialized to the given list of FontFace objects,
        // filtered to only those contained in the FontFaceSet.
        let font_faces: Vec<DomRoot<FontFace>> = font_faces
            .iter()
            .filter(|font_face| self.contains_face(font_face))
            .cloned()
            .collect();

        let event = FontFaceSetLoadEvent::new(cx, &self.global(), event_name, &font_faces);
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    /// Runs the CSS cascade to ensure that new `@font-face` rules have
    /// an entry in this set.
    fn flush_author_font_set(&self, cx: &mut JSContext) {
        // FIXME: Use a new sort of ReflowGoal that only runs the CSS cascade without
        //        building a new box tree or running any sort of layout really.
        //        We query for the box area here, but we're not interested in the result.
        // Workers have no stylesheets, so there is nothing to flush for them.
        if let Some(window) = DomRoot::downcast::<Window>(self.global()) {
            let document = window.Document();
            if document.stylesheets_changed_since_last_reflow() {
                window.reflow(cx, ReflowGoal::LayoutQuery(QueryMsg::BoxArea));
            }
        }
    }

    /// Marks the entries corresponding to removed `@font-face` rules as not [css-connected].
    ///
    /// [css-connected]: https://drafts.csswg.org/css-font-loading/#css-connected
    pub(crate) fn notify_font_face_rules_removed(
        &self,
        cx: &mut JSContext,
        removed_font_face_rules: &[ServoArc<FontFaceRuleInfo>],
    ) {
        let matching_font_face_objects: Vec<DomRoot<FontFace>> = {
            let entries = self.set_entries.borrow();
            removed_font_face_rules
                .iter()
                .filter_map(|removed_font_face_rule| {
                    let matching_font_face_object = entries
                        .iter()
                        .find(|entry| entry.is_connected_to_font_face_rule(removed_font_face_rule));
                    if matching_font_face_object.is_none() {
                        if cfg!(debug_assertions) {
                            unreachable!("Removed @font-face that was not previously present");
                        }
                        log::warn!("Removed @font-face that was not previously present");
                    }
                    matching_font_face_object.map(|font_face| font_face.as_rooted())
                })
                .collect()
        };

        for matching_font_face_object in matching_font_face_objects {
            // https://drafts.csswg.org/css-font-loading/#font-face-css-connection:
            // > If a @font-face rule is removed from the document, its corresponding FontFace object is no longer CSS-connected.
            // > The connection is not restorable by any means.
            matching_font_face_object.disconnect_from_css();

            // The load of a removed `@font-face` rule is cancelled, so it will never finish.
            self.remove_from_loading_fonts(cx, &matching_font_face_object);
        }
    }

    /// Adds the `FontFace` of a newly added `@font-face` rule to this set. The font of the rule
    /// starts loading right away, so the `FontFace` is also added to the [[LoadingFonts]] list.
    pub(crate) fn add_css_connected_font_face(&self, cx: &mut JSContext, font_face: &FontFace) {
        self.set_entries
            .safe_borrow_mut(cx.no_gc())
            .push(Dom::from_ref(font_face));
        self.handle_font_face_status_changed(cx, font_face);
    }

    /// Updates the `FontFace`s connected `@font-face` rules whose fonts finished loading.
    pub(crate) fn handle_finished_web_font_loads(
        &self,
        cx: &mut JSContext,
        finished_loads: Vec<FinishedWebFontLoad>,
    ) {
        // Find the matching `FontFace`s first, so that the set entries are not borrowed while
        // their status changes.
        let matching_font_faces: Vec<(DomRoot<FontFace>, bool)> = {
            let entries = self.set_entries.borrow();
            finished_loads
                .iter()
                .filter_map(|finished_load| {
                    let font_face = entries.iter().find(|entry| {
                        entry.is_connected_to_font_face_rule(&finished_load.font_face_rule)
                    })?;
                    Some((font_face.as_rooted(), finished_load.succeeded))
                })
                .collect()
        };

        for (font_face, succeeded) in matching_font_faces {
            if font_face.handle_css_font_load_finished(cx, succeeded) {
                self.handle_font_face_status_changed(cx, &font_face);
            }
        }
    }

    /// Uses the font matching rules to select font faces within `self` that can be used to
    /// render the provided text.
    ///
    /// This is used to implement Step 6 of
    /// <https://drafts.csswg.org/css-font-loading/#find-the-matching-font-faces>.
    fn query_fonts(
        &self,
        global: &GlobalScope,
        target_family: &FamilyName,
        sample_text: &str,
    ) -> Vec<DomRoot<FontFace>> {
        let mut matching_fonts = Vec::default();
        for font in self.set_entries.borrow().iter() {
            // CSS-connected font faces already have a parsed rule. For font faces created
            // with the FontFace constructor, parse one from their family and descriptors.
            let css_font_face_rule = font.css_font_face_rule();
            let parsed_font_face_rule;
            let descriptors = match css_font_face_rule.as_ref() {
                Some(font_face_rule) => &font_face_rule.descriptors,
                None => {
                    let Ok(font_face_rule) = font.font_face_rule(global) else {
                        continue;
                    };
                    parsed_font_face_rule = font_face_rule;
                    &parsed_font_face_rule.descriptors
                },
            };

            if descriptors
                .font_family
                .as_ref()
                .is_none_or(|family| family != target_family)
            {
                continue;
            }

            if descriptors
                .unicode_range
                .as_ref()
                .is_some_and(|ranges| !any_character_in_any_unicode_range(sample_text, ranges))
            {
                continue;
            }

            // FIXME: Check other fields (weight, style, ...) here too. We need to investigate what other
            // browsers are doing, because at this point the font isn't actually loaded yet,
            // so the full descriptor is not available.
            matching_fonts.push(font.as_rooted());
        }

        matching_fonts
    }

    /// <https://drafts.csswg.org/css-font-loading/#find-the-matching-font-faces>
    fn find_the_matching_font_faces(
        &self,
        global: &GlobalScope,
        font: &str,
        sample_text: &str,
    ) -> Result<Vec<DomRoot<FontFace>>, FontQuerySyntaxError> {
        // Step 1. (Parse "font") and Step 2. (Unpack font shorthand) are implemented
        // in FontQueryParameters::parse.
        let parameters = FontQueryParameters::parse(global, font)?;

        // Step 2. If text was not explicitly provided, let it be a string containing a
        // single space character (U+0020 SPACE).
        // Note: "text" is not optional in our implementation yet.

        // Step 4. Let available font faces be the available font faces within source.
        // If the allow system fonts flag is specified, add all system fonts to available font faces.

        // Step 5. Let matched font faces initially be an empty list.
        let mut matched_faces = vec![];

        // Step 6. For each family in font family list, use the font matching rules to select the font faces
        // from available font faces that match the font style, and add them to matched font faces.
        // The use of the unicodeRange attribute means that this may be more than just a single font face.
        // Step 7. If matched font faces is empty, set the found faces flag to false. Otherwise, set it to true.
        // Note We don't need this yet.
        // Step 8. For each font face in matched font faces, if its defined unicode-range does not include the
        // codepoint of at least one character in text, remove it from the list.
        for family in parameters.families.list.iter() {
            let SingleFontFamily::FamilyName(target_family) = family else {
                continue; // Skip generic font faces
            };

            matched_faces.extend_from_slice(&self.query_fonts(global, target_family, sample_text));
        }

        // Step 9. Return matched font faces and the found faces flag.
        Ok(matched_faces)
    }
}

impl FontFaceSetMethods<crate::DomTypeHolder> for FontFaceSet {
    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-ready>
    fn Ready(&self, cx: &mut JSContext) -> RootedPromise {
        if self.promise.borrow().is_fulfilled() {
            // There may be pending style changes that cause new web fonts to start loading,
            // re-initializing document.fonts.ready.
            self.flush_author_font_set(cx);
        }
        self.promise.borrow().root(cx)
    }

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-status>
    fn Status(&self) -> FontFaceSetLoadStatus {
        self.status.get()
    }

    // <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-onloading>
    event_handler!(loading, GetOnloading, SetOnloading);

    // <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-onloadingdone>
    event_handler!(loadingdone, GetOnloadingdone, SetOnloadingdone);

    // <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-onloadingerror>
    event_handler!(loadingerror, GetOnloadingerror, SetOnloadingerror);

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-add>
    fn Add(&self, cx: &mut JSContext, font_face: &FontFace) -> Fallible<DomRoot<FontFaceSet>> {
        // Step 1. If font is already in the FontFaceSet’s set entries,
        // skip to the last step of this algorithm immediately.
        if self.contains_face(font_face) {
            return Ok(DomRoot::from_ref(self));
        }

        // Step 2. If font is CSS-connected, throw an InvalidModificationError
        // exception and exit this algorithm immediately.
        if font_face.is_css_connected() {
            return Err(Error::InvalidModification(Some(
                "Cannot add CSS-connected FontFace to FontFaceSet".to_owned(),
            )));
        }

        // Step 3. Add the font argument to the FontFaceSet’s set entries.
        self.set_entries
            .safe_borrow_mut(cx.no_gc())
            .push(Dom::from_ref(font_face));
        font_face.set_associated_font_face_set(self);

        // Step 4. If font’s status attribute is "loading":
        // Step 4.1 If the FontFaceSet’s [[LoadingFonts]] list is empty, switch the FontFaceSet to loading.
        // Step 4.2 Append font to the FontFaceSet’s [[LoadingFonts]] list.
        self.handle_font_face_status_changed(cx, font_face);

        // Step 5. Return the FontFaceSet.
        Ok(DomRoot::from_ref(self))
    }

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-delete>
    fn Delete(&self, cx: &mut JSContext, to_delete: &FontFace) -> bool {
        // Step 1. If font is CSS-connected, return false and exit this algorithm immediately.
        if to_delete.is_css_connected() {
            return false;
        }

        // Step 2. Let deleted be the result of removing font from the FontFaceSet’s set entries.
        let deleted = self.delete_face(to_delete);

        // Step 3. If font is present in the FontFaceSet’s [[LoadedFonts]], or [[FailedFonts]] lists, remove it.
        self.loaded_fonts
            .safe_borrow_mut(cx.no_gc())
            .retain(|face| &**face != to_delete);
        self.failed_fonts
            .safe_borrow_mut(cx.no_gc())
            .retain(|face| &**face != to_delete);

        // Step 4. If font is present in the FontFaceSet’s [[LoadingFonts]] list, remove it. If font was the last
        // item in that list (and so the list is now empty), switch the FontFaceSet to loaded.
        let was_loading = self.remove_from_loading_fonts(cx, to_delete);
        let now_empty = self.loading_fonts.borrow().is_empty();
        if was_loading && now_empty {
            self.maybe_switch_worker_set_to_loaded(cx);
        }

        // Step 5. Return deleted.
        deleted
    }

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-clear>
    fn Clear(&self, cx: &mut JSContext) {
        self.flush_author_font_set(cx);

        // Step 1. Remove all non-CSS-connected items from the FontFaceSet’s set entries,
        // its [[LoadedFonts]] list, and its [[FailedFonts]] list.
        self.set_entries.safe_borrow_mut(cx.no_gc()).clear();
        self.loaded_fonts.safe_borrow_mut(cx.no_gc()).clear();
        self.failed_fonts.safe_borrow_mut(cx.no_gc()).clear();

        // Step 2. If the FontFaceSet’s [[LoadingFonts]] list is non-empty, remove all items from it,
        // then switch the FontFaceSet to loaded.
        let was_loading = !self.loading_fonts.borrow().is_empty();
        if was_loading {
            self.loading_fonts.safe_borrow_mut(cx.no_gc()).clear();
            self.maybe_switch_worker_set_to_loaded(cx);
        }
    }

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-load>
    fn Load(&self, cx: &mut JSContext, font: DOMString, text: DOMString) -> RootedPromise {
        // Step 1. Let font face set be the FontFaceSet object this method was called on. Let
        // promise be a newly-created promise object.
        let load_promise = Promise::new(cx, &self.global());

        // Step 2. Return promise. Complete the rest of these steps asynchronously.
        #[derive(MallocSizeOf, JSTraceable)]
        #[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
        struct LoadPromiseFulfillmentHandler {
            /// The font faces that this should wait on.
            ///
            /// (Our current implementation waits for `document.fonts.ready` instead)
            font_face_objects: Vec<Dom<FontFace>>,

            load_promise: TracedPromise,
        }
        impl Callback for LoadPromiseFulfillmentHandler {
            fn callback(&self, cx: &mut CurrentRealm, _: Handle<Value>) {
                let font_face_objects: Vec<DomRoot<FontFace>> = self
                    .font_face_objects
                    .iter()
                    .map(|font_face| font_face.as_rooted())
                    .collect();
                self.load_promise.resolve_native(cx, &font_face_objects);
            }
        }

        // Step 4. Queue a task to run the following steps synchronously:
        let trusted_this = Trusted::new(self);
        let trusted_load_promise = TrustedPromise::from(&load_promise);
        let font = font.to_string();
        let text = text.to_string();
        self.global()
            .task_manager()
            .font_loading_task_source()
            .queue(task!(resolve_font_face_set_load_task: move |cx| {
                let load_promise = trusted_load_promise.root(cx);
                let this = trusted_this.root();

                // Step 3. Find the matching font faces from font face set using the font and text
                // arguments passed to the function, and let font face list be the return value (ignoring
                // the found faces flag). If a syntax error was returned, reject promise with a SyntaxError
                // exception and terminate these steps.
                let Ok(font_face_objects) = this.find_the_matching_font_faces(&this.global(), &font, &text) else {
                    load_promise.reject_error(cx, Error::Syntax(Some("Failed to parse font query".into())));
                    return;
                };

                // Step 4.1. For all of the font faces in the font face list, call their load()
                // method.
                // Step 4.2. Resolve promise with the result of waiting for all of the
                // [[FontStatusPromise]]s of each font face in the font face list, in order.
                //
                // TODO: These steps are not implemented. Instead we wait until all fonts
                // are loaded by resolving the returned promise when
                // `document.fonts.ready` is resolved. The return list of fonts will not
                // be correct, but any code that waits on the promise will have
                // conservatively consistent behavior. This is important for preventing
                // intermittent results in WPT tests.
                let global = this.global();
                let handler = PromiseNativeHandler::new(
                    cx,
                    &global,
                    Some(Box::new(LoadPromiseFulfillmentHandler {
                        font_face_objects: font_face_objects.into_iter().map(|font_face| font_face.as_traced()).collect(),
                        load_promise: load_promise.to_traced(),
                    })),
                    None,
                );

                let ready_promise = this.Ready(cx);
                let mut realm = enter_auto_realm(cx, &*global);
                ready_promise.append_native_handler(&mut realm.current_realm(), &handler);
            }));

        // Step 2. Return promise. Complete the rest of these steps asynchronously.
        load_promise
    }

    /// <https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-check>
    fn Check(&self, font: DOMString, text: DOMString) -> Fallible<bool> {
        // Step 1. Let font face set be the FontFaceSet object this method was called on.

        // Step 2. Find the matching font faces from font face set using the font and text
        // arguments passed to the function, and including system fonts, and let font face list
        // be the returned list of font faces, and found faces be the returned found faces flag.
        // If a syntax error was returned, throw a SyntaxError exception and terminate these steps.
        let font = font.to_string();
        let text = text.to_string();
        let Ok(font_face_list) = self.find_the_matching_font_faces(&self.global(), &font, &text)
        else {
            return Err(Error::Syntax(Some("Failed to parse font query".into())));
        };

        // Step 3. If font face list is empty, or all fonts in the font face list either have a
        // status attribute of "loaded" or are system fonts, return true. Otherwise, return false.
        //
        // Note: font face list never contains system fonts, because Servo's matching doesn't add them.
        Ok(font_face_list
            .iter()
            .all(|font_face| font_face.Status() == FontFaceLoadStatus::Loaded))
    }

    /// <https://html.spec.whatwg.org/multipage/#customstateset>
    fn Size(&self, cx: &mut JSContext) -> u32 {
        self.size(cx)
    }
}

impl Setlike for FontFaceSet {
    type Key = DomRoot<FontFace>;

    #[inline(always)]
    fn get_index(&self, cx: &mut JSContext, index: u32) -> Option<Self::Key> {
        self.flush_author_font_set(cx);
        self.set_entries
            .borrow()
            .get(index as usize)
            .map(|face| face.as_rooted())
    }

    #[inline(always)]
    fn size(&self, cx: &mut JSContext) -> u32 {
        self.flush_author_font_set(cx);
        self.set_entries.borrow().len() as u32
    }

    #[inline(always)]
    fn add(&self, cx: &mut JSContext, face: Self::Key) {
        self.set_entries
            .safe_borrow_mut(cx.no_gc())
            .push(face.as_traced());
    }

    #[inline(always)]
    fn has(&self, cx: &mut JSContext, target: Self::Key) -> bool {
        self.flush_author_font_set(cx);
        self.contains_face(&target)
    }

    #[inline(always)]
    fn clear(&self, cx: &mut JSContext) {
        self.flush_author_font_set(cx);
        self.set_entries.safe_borrow_mut(cx.no_gc()).clear();
    }

    #[inline(always)]
    fn delete(&self, cx: &mut JSContext, to_delete: Self::Key) -> bool {
        self.flush_author_font_set(cx);
        self.delete_face(&to_delete)
    }
}

/// Represents a parsed query for [`FontFaceSet::load`] and [`FontFaceSet::check`].
///
/// [`FontFaceSet::load`]: https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-load
/// [`FontFaceSet::check`]: https://drafts.csswg.org/css-font-loading/#dom-fontfaceset-check
struct FontQueryParameters {
    families: FontFamilyList,
    // TODO: Store a font descriptor here once we actually use that for matching.
}

/// Returned from <https://drafts.csswg.org/css-font-loading/#find-the-matching-font-faces> to indicate failure.
struct FontQuerySyntaxError;

impl FontQueryParameters {
    /// Implements Steps 1 and 3 of <https://drafts.csswg.org/css-font-loading/#find-the-matching-font-faces>.
    fn parse(global: &GlobalScope, font: &str) -> Result<Self, FontQuerySyntaxError> {
        // Step 1. Parse font using the CSS value syntax of the font property.
        // If a syntax error occurs, return a syntax error.
        // If the parsed value is a CSS-wide keyword, return a syntax error.
        // Absolutize all relative lengths against the initial values of the corresponding properties.
        // (For example, a relative font weight like bolder is evaluated against the initial value normal.)
        // Step 3. Let font family list be the list of font families parsed from font,
        // and font style be the other font style attributes parsed from font.
        let font_family;

        let document = global.downcast::<Window>().map(|window| window.Document());
        let urlextradata = UrlExtraData(global.api_base_url().get_arc());
        let parser_context = match &document {
            Some(document) => parser_context_for_document(
                document,
                CssRuleType::FontFace,
                ParsingMode::DEFAULT,
                &urlextradata,
            ),
            None => parser_context_for_worker(
                CssRuleType::FontFace,
                ParsingMode::DEFAULT,
                &urlextradata,
                None,
            ),
        };

        let mut parser = Parser::new(font);
        let Ok(font_shorthand) =
            parser.parse_entirely(|parser| font::parse_value(&parser_context, parser))
        else {
            return Err(FontQuerySyntaxError);
        };

        match font_shorthand.font_family {
            specified_font::FontFamily::Values(family_list) => font_family = family_list,
            specified_font::FontFamily::System(_) => return Err(FontQuerySyntaxError),
        }

        Ok(Self {
            families: font_family,
        })
    }
}

fn any_character_in_any_unicode_range(text: &str, unicode_ranges: &[UnicodeRange]) -> bool {
    for character in text.chars() {
        for unicode_range in unicode_ranges {
            if (unicode_range.start..=unicode_range.end).contains(&(character as u32)) {
                return true;
            }
        }
    }
    false
}
