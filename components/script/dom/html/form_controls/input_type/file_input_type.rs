/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::cell::Ref;
use std::path::PathBuf;
use std::str::FromStr;

use embedder_traits::{EmbedderControlRequest, FilePickerRequest, FilterPattern, SelectedFile};
use html5ever::local_name;
use js::context::{JSContext, NoGC};
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::FileListBinding::FileListMethods;
use script_bindings::codegen::GenericBindings::HTMLButtonElementBinding::HTMLButtonElementMethods;
use script_bindings::codegen::GenericBindings::HTMLElementBinding::HTMLElementMethods;
use script_bindings::codegen::GenericBindings::HTMLInputElementBinding::HTMLInputElementMethods;
use script_bindings::codegen::GenericBindings::NodeBinding::NodeMethods;
use script_bindings::domstring::DOMString;
use script_bindings::inheritance::Castable;
use script_bindings::root::Dom;
use style::selector_parser::PseudoElement;
use style::str::split_commas;

use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::document_embedder_controls::ControlElement;
use crate::dom::element::Element;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::file::File;
use crate::dom::filelist::FileList;
use crate::dom::html::form_controls::htmlinputelement::HTMLInputElement;
use crate::dom::html::form_controls::input_type::{
    SpecificInputActivationType, SpecificInputType, ValueChangeEvents,
};
use crate::dom::htmlbuttonelement::HTMLButtonElement;
use crate::dom::htmlelement::HTMLElement;
use crate::dom::input_type::text_input_widget::TextInputWidget;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::shadowroot::shadowroot::ShadowRoot;
use crate::dom::shadowroot::ua_shadowroot::{SpecificShadowTree, UAShadowRoot};

const DEFAULT_FILE_INPUT_VALUE: &str = "No file chosen";
const DEFAULT_FILE_INPUT_MULTIPLE_VALUE: &str = "No files chosen";
const SELECTOR_BUTTON_TEXT: &str = "Choose file";
const SELECTOR_BUTTON_MULTIPLE_TEXT: &str = "Choose files";

#[derive(Default, JSTraceable, MallocSizeOf, PartialEq)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct FileInputType {
    filelist: MutNullableDom<FileList>,
    shadow_tree: DomRefCell<Option<FileInputShadowTree>>,
}

#[derive(Clone, Copy)]
pub(crate) struct FileInputActivation;

impl FileInputType {
    pub(crate) fn handle_file_picker_response(
        &self,
        cx: &mut js::context::JSContext,
        input: &HTMLInputElement,
        response: Option<Vec<SelectedFile>>,
    ) {
        let mut files = Vec::new();

        if let Some(pending_webdriver_reponse) = input.take_pending_webdriver_response() {
            // From: <https://w3c.github.io/webdriver/#dfn-dispatch-actions-for-a-string>
            // "Complete implementation specific steps equivalent to setting the selected
            // files on the input element. If multiple is true files are be appended to
            // element's selected files."
            //
            // Note: This is annoying.
            if input.Multiple() &&
                let Some(filelist) = self.get_files()
            {
                files = filelist.iter_files().map(|file| file.as_rooted()).collect();
            }

            let number_files_selected = response.as_ref().map(Vec::len).unwrap_or_default();
            pending_webdriver_reponse.finish(number_files_selected);
        }

        let Some(response_files) = response else {
            return;
        };

        let from_directory = response_files
            .iter()
            .any(|file| file.relative_path.is_some());

        let window = input.owner_window();
        files.extend(
            response_files
                .into_iter()
                .map(|file| File::new_from_selected(cx, &window, file)),
        );

        // Only use the last file if this isn't a multi-select or webkitdirectory file input. This could
        // happen if the attribute changed after the file dialog was initiated.
        if !input.Multiple() && !from_directory {
            files = files
                .pop()
                .map(|last_file| vec![last_file])
                .unwrap_or_default();
        }

        self.set_files(&FileList::new(cx, &window, files));
        input.value_changed(cx, true);
        input.fire_value_change_events(cx, ValueChangeEvents::Input | ValueChangeEvents::Change);
    }
}

impl SpecificInputType for FileInputType {
    fn text_input_widget(&self) -> Option<&DomRefCell<TextInputWidget>> {
        None
    }

    /// <https://html.spec.whatwg.org/multipage/#file-upload-state-(type=file):suffering-from-being-missing>
    fn suffers_from_being_missing(
        &self,
        _no_gc: &NoGC,
        input: &HTMLInputElement,
        _value: &DOMString,
    ) -> bool {
        input.Required() && self.filelist.get().is_none_or(|files| files.Length() == 0)
    }

    fn value_for_shadow_dom(&self, input: &HTMLInputElement) -> DOMString {
        let Some(filelist) = self.filelist.get() else {
            if input.Multiple() {
                return DEFAULT_FILE_INPUT_MULTIPLE_VALUE.into();
            }
            return DEFAULT_FILE_INPUT_VALUE.into();
        };
        let length = filelist.Length();
        if length > 1 {
            return format!("{length} files").into();
        }

        let Some(first_item) = filelist.Item(0) else {
            if input.Multiple() {
                return DEFAULT_FILE_INPUT_MULTIPLE_VALUE.into();
            }
            return DEFAULT_FILE_INPUT_VALUE.into();
        };
        first_item.name().clone().root()
    }

    fn show_the_picker_if_applicable(&self, cx: &mut JSContext, input: &HTMLInputElement) {
        self.select_files(cx, input, None)
    }

    /// Select files by invoking UI or by passed in argument.
    ///
    /// <https://html.spec.whatwg.org/multipage/#file-upload-state-(type=file)>
    fn select_files(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        test_paths: Option<Vec<DOMString>>,
    ) {
        let current_paths = match &test_paths {
            Some(test_paths) => test_paths
                .iter()
                .filter_map(|path_str| PathBuf::from_str(&path_str.str()).ok())
                .collect(),
            // TODO: This should get the pathnames of the current files, but we currently don't have
            // that information in Script. It should be passed through here.
            None => Default::default(),
        };

        let accept_current_paths_for_testing = test_paths.is_some();
        input
            .owner_document()
            .embedder_controls()
            .show_embedder_control(
                cx,
                ControlElement::FileInput(Dom::from_ref(input)),
                EmbedderControlRequest::FilePicker(FilePickerRequest {
                    origin: input.owner_window().origin().immutable().clone(),
                    current_paths,
                    filter_patterns: filter_from_accept(&input.Accept()),
                    allow_select_multiple: input.Multiple(),
                    accept_current_paths_for_testing,
                    select_directory: input.Webkitdirectory(),
                }),
                None,
            );
    }

    fn get_files(&self) -> Option<DomRoot<FileList>> {
        self.filelist.get()
    }

    fn set_files(&self, filelist: &FileList) {
        self.filelist.set(Some(filelist))
    }

    fn update_shadow_tree(&self, cx: &mut JSContext, input: &HTMLInputElement) {
        self.ensure_shadow_tree(cx, input.upcast())
            .update(cx, self, input)
    }
}

impl SpecificInputActivationType for FileInputActivation {
    /// <https://html.spec.whatwg.org/multipage/#file-upload-state-(type=file):input-activation-behavior>
    fn activation_behavior(
        &self,
        cx: &mut js::context::JSContext,
        input: &HTMLInputElement,
        _event: &Event,
        _target: &EventTarget,
    ) {
        input.show_the_picker_if_applicable(cx);
    }
}

/// <https://html.spec.whatwg.org/multipage/#attr-input-accept>
fn filter_from_accept(s: &DOMString) -> Vec<FilterPattern> {
    let mut filter = vec![];
    for p in split_commas(&s.str()) {
        let p = p.trim();
        if let Some('.') = p.chars().next() {
            filter.push(FilterPattern(p[1..].to_string()));
        } else if let Some(exts) = mime_guess::get_mime_extensions_str(p) {
            for ext in exts {
                filter.push(FilterPattern(ext.to_string()));
            }
        }
    }

    filter
}

#[derive(Clone, JSTraceable, MallocSizeOf, PartialEq)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
/// Contains references to the elements in the shadow tree for `<input type=file>`.
///
/// The shadow tree consists of the file selector button and a span for the chosen files text.
pub(crate) struct FileInputShadowTree {
    selector_button: Dom<Element>,
    value_container: Dom<Element>,
}

impl FileInputShadowTree {
    pub(crate) fn new(cx: &mut JSContext, shadow_root: &Node) -> Self {
        let document = shadow_root.owner_document();
        let selector_button =
            Self::create_element_in_ua_shadowroot(cx, &document, local_name!("button"));

        selector_button
            .downcast::<HTMLButtonElement>()
            .expect("This should be guaranteed by the element type used above")
            .SetType(cx, DOMString::from_static("button"));

        selector_button
            .downcast::<HTMLElement>()
            .expect("This should be guaranteed by the element type used above")
            .SetTabIndex(cx, -1);

        let _ = shadow_root.AppendChild(cx, selector_button.upcast());

        selector_button
            .upcast::<Node>()
            .set_implemented_pseudo_element(PseudoElement::FileSelectorButton);

        let value_container =
            Self::create_element_in_ua_shadowroot(cx, &document, local_name!("span"));

        let _ = shadow_root.AppendChild(cx, value_container.upcast());

        Self {
            selector_button: selector_button.as_traced(),
            value_container: value_container.as_traced(),
        }
    }
}

impl SpecificShadowTree<HTMLInputElement, FileInputType> for FileInputShadowTree {
    fn update(
        &self,
        cx: &mut JSContext,
        file_input: &FileInputType,
        input_element: &HTMLInputElement,
    ) {
        if input_element.Multiple() {
            self.selector_button
                .upcast::<Node>()
                .set_text_content_for_element(
                    cx,
                    Some(DOMString::from_static(SELECTOR_BUTTON_MULTIPLE_TEXT)),
                );
        } else {
            self.selector_button
                .upcast::<Node>()
                .set_text_content_for_element(
                    cx,
                    Some(DOMString::from_static(SELECTOR_BUTTON_TEXT)),
                );
        }

        self.selector_button
            .downcast::<HTMLButtonElement>()
            .expect("The selector button should be a button")
            .SetDisabled(cx, input_element.is_form_element_disabled());

        self.value_container
            .upcast::<Node>()
            .set_text_content_for_element(cx, Some(file_input.value_for_shadow_dom(input_element)));
    }
}

impl UAShadowRoot<FileInputShadowTree> for FileInputType {
    fn store_for_shadow_tree(&self, cx: &mut JSContext, shadow_root: DomRoot<ShadowRoot>) {
        *self.shadow_tree.safe_borrow_mut(cx.no_gc()) =
            Some(FileInputShadowTree::new(cx, shadow_root.upcast()));
    }

    fn borrow_for_shadow_tree(&self) -> Ref<'_, Option<FileInputShadowTree>> {
        self.shadow_tree.borrow()
    }
}
