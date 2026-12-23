/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use bitflags::bitflags;
use embedder_traits::InputMethodType;
use js::context::{JSContext, NoGC};
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::HTMLInputElementBinding::HTMLInputElementMethods;
use script_bindings::domstring::DOMString;
use script_bindings::root::DomRoot;
use stylo_atoms::{Atom, atom};
use time::OffsetDateTime;

use crate::dom::element::AttributeMutation;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::filelist::FileList;
use crate::dom::html::form_controls::htmlinputelement::{
    HTMLInputElement, InputActivationState, ValueMode,
};
use crate::dom::html::form_controls::input_type::button_input_type::{
    ButtonInputActivation, ButtonInputType,
};
use crate::dom::html::form_controls::input_type::checkbox_input_type::{
    CheckboxInputActivation, CheckboxInputType,
};
use crate::dom::html::form_controls::input_type::color_input_type::{
    ColorInputActivation, ColorInputType,
};
use crate::dom::html::form_controls::input_type::date_input_type::DateInputType;
use crate::dom::html::form_controls::input_type::datetime_local_input_type::DatetimeLocalInputType;
use crate::dom::html::form_controls::input_type::email_input_type::EmailInputType;
use crate::dom::html::form_controls::input_type::file_input_type::{
    FileInputActivation, FileInputType,
};
use crate::dom::html::form_controls::input_type::hidden_input_type::HiddenInputType;
use crate::dom::html::form_controls::input_type::image_input_type::{
    ImageInputActivation, ImageInputType,
};
use crate::dom::html::form_controls::input_type::month_input_type::MonthInputType;
use crate::dom::html::form_controls::input_type::number_input_type::NumberInputType;
use crate::dom::html::form_controls::input_type::password_input_type::PasswordInputType;
use crate::dom::html::form_controls::input_type::radio_input_type::{
    RadioInputActivation, RadioInputType,
};
use crate::dom::html::form_controls::input_type::range_input_type::RangeInputType;
use crate::dom::html::form_controls::input_type::reset_input_type::{
    ResetInputActivation, ResetInputType,
};
use crate::dom::html::form_controls::input_type::search_input_type::SearchInputType;
use crate::dom::html::form_controls::input_type::submit_input_type::{
    SubmitInputActivation, SubmitInputType,
};
use crate::dom::html::form_controls::input_type::tel_input_type::TelInputType;
use crate::dom::html::form_controls::input_type::text_input_type::TextInputType;
use crate::dom::html::form_controls::input_type::time_input_type::TimeInputType;
use crate::dom::html::form_controls::input_type::url_input_type::UrlInputType;
use crate::dom::html::form_controls::input_type::week_input_type::WeekInputType;
use crate::dom::htmlformelement::HTMLFormElement;
use crate::dom::input_type::text_input_widget::TextInputWidget;
use crate::dom::node::{MoveContext, UnbindContext};

pub(crate) mod button_input_type;
pub(crate) mod checkbox_input_type;
pub(crate) mod color_input_type;
pub(crate) mod date_input_type;
pub(crate) mod datetime_local_input_type;
pub(crate) mod email_input_type;
pub(crate) mod file_input_type;
pub(crate) mod hidden_input_type;
pub(crate) mod image_input_type;
pub(crate) mod month_input_type;
pub(crate) mod number_input_type;
pub(crate) mod password_input_type;
pub(crate) mod radio_input_type;
pub(crate) mod range_input_type;
pub(crate) mod reset_input_type;
pub(crate) mod search_input_type;
pub(crate) mod submit_input_type;
pub(crate) mod tel_input_type;
pub(crate) mod text_input_type;
pub(crate) mod text_input_widget;
pub(crate) mod text_value_widget;
pub(crate) mod time_input_type;
pub(crate) mod url_input_type;
pub(crate) mod week_input_type;

/// <https://html.spec.whatwg.org/multipage/#attr-input-type>
#[derive(JSTraceable, MallocSizeOf, PartialEq)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) enum InputType {
    /// <https://html.spec.whatwg.org/multipage/#button-state-(type=button)>
    Button(ButtonInputType),

    /// <https://html.spec.whatwg.org/multipage/#checkbox-state-(type=checkbox)>
    Checkbox(CheckboxInputType),

    /// <https://html.spec.whatwg.org/multipage/#color-state-(type=color)>
    Color(ColorInputType),

    /// <https://html.spec.whatwg.org/multipage/#date-state-(type=date)>
    Date(DateInputType),

    /// <https://html.spec.whatwg.org/multipage/#local-date-and-time-state-(type=datetime-local)>
    DatetimeLocal(DatetimeLocalInputType),

    /// <https://html.spec.whatwg.org/multipage/#email-state-(type=email)>
    Email(EmailInputType),

    /// <https://html.spec.whatwg.org/multipage/#file-upload-state-(type=file)>
    File(FileInputType),

    /// <https://html.spec.whatwg.org/multipage/#hidden-state-(type=hidden)>
    Hidden(HiddenInputType),

    /// <https://html.spec.whatwg.org/multipage/#image-button-state-(type=image)>
    Image(ImageInputType),

    /// <https://html.spec.whatwg.org/multipage/#month-state-(type=month)>
    Month(MonthInputType),

    /// <https://html.spec.whatwg.org/multipage/#number-state-(type=number)>
    Number(NumberInputType),

    /// <https://html.spec.whatwg.org/multipage/#password-state-(type=password)>
    Password(PasswordInputType),

    /// <https://html.spec.whatwg.org/multipage/#radio-button-state-(type=radio)>
    Radio(RadioInputType),

    /// <https://html.spec.whatwg.org/multipage/#range-state-(type=range)>
    Range(RangeInputType),

    /// <https://html.spec.whatwg.org/multipage/#reset-button-state-(type=reset)>
    Reset(ResetInputType),

    /// <https://html.spec.whatwg.org/multipage/#text-(type=text)-state-and-search-state-(type=search)>
    Search(SearchInputType),

    /// <https://html.spec.whatwg.org/multipage/#submit-button-state-(type=submit)>
    Submit(SubmitInputType),

    /// <https://html.spec.whatwg.org/multipage/#telephone-state-(type=tel)>
    Tel(TelInputType),

    /// <https://html.spec.whatwg.org/multipage/#text-(type=text)-state-and-search-state-(type=search)>
    Text(TextInputType),

    /// <https://html.spec.whatwg.org/multipage/#time-state-(type=time)>
    Time(TimeInputType),

    /// <https://html.spec.whatwg.org/multipage/#url-state-(type=url)>
    Url(UrlInputType),

    /// <https://html.spec.whatwg.org/multipage/#week-state-(type=week)>
    Week(WeekInputType),
}

#[derive(Clone, Copy)]
pub(crate) enum InputActivationType {
    Button(ButtonInputActivation),
    Checkbox(CheckboxInputActivation),
    Color(ColorInputActivation),
    File(FileInputActivation),
    Image(ImageInputActivation),
    Radio(RadioInputActivation),
    Reset(ResetInputActivation),
    Submit(SubmitInputActivation),
}

impl InputActivationType {
    pub(crate) fn new_from_input_type(input_type: &InputType) -> Option<Self> {
        match input_type {
            InputType::Button(_) => Some(Self::Button(ButtonInputActivation)),
            InputType::Checkbox(_) => Some(Self::Checkbox(CheckboxInputActivation)),
            InputType::Color(_) => Some(Self::Color(ColorInputActivation)),
            InputType::File(_) => Some(Self::File(FileInputActivation)),
            InputType::Image(_) => Some(Self::Image(ImageInputActivation)),
            InputType::Radio(_) => Some(Self::Radio(RadioInputActivation)),
            InputType::Reset(_) => Some(Self::Reset(ResetInputActivation)),
            InputType::Submit(_) => Some(Self::Submit(SubmitInputActivation)),
            _ => None,
        }
    }

    pub(crate) fn as_specific(&self) -> &dyn SpecificInputActivationType {
        match self {
            Self::Button(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Checkbox(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Color(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::File(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Image(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Radio(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Reset(input_type) => input_type as &dyn SpecificInputActivationType,
            Self::Submit(input_type) => input_type as &dyn SpecificInputActivationType,
        }
    }
}

impl InputType {
    pub(crate) fn new_from_atom(value: &Atom) -> Self {
        if value.eq_ignore_ascii_case(&atom!("button")) {
            InputType::Button(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("checkbox")) {
            InputType::Checkbox(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("color")) {
            InputType::Color(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("date")) {
            InputType::Date(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("datetime-local")) {
            InputType::DatetimeLocal(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("email")) {
            InputType::Email(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("file")) {
            InputType::File(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("hidden")) {
            InputType::Hidden(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("image")) {
            InputType::Image(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("month")) {
            InputType::Month(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("number")) {
            InputType::Number(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("password")) {
            InputType::Password(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("radio")) {
            InputType::Radio(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("range")) {
            InputType::Range(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("reset")) {
            InputType::Reset(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("search")) {
            InputType::Search(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("submit")) {
            InputType::Submit(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("tel")) {
            InputType::Tel(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("text")) {
            InputType::Text(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("time")) {
            InputType::Time(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("url")) {
            InputType::Url(Default::default())
        } else if value.eq_ignore_ascii_case(&atom!("week")) {
            InputType::Week(Default::default())
        } else {
            InputType::Text(Default::default())
        }
    }

    pub(crate) fn new_text() -> Self {
        Self::Text(TextInputType::default())
    }

    pub(crate) fn as_specific(&self) -> &dyn SpecificInputType {
        match self {
            Self::Button(input_type) => input_type as &dyn SpecificInputType,
            Self::Checkbox(input_type) => input_type as &dyn SpecificInputType,
            Self::Color(input_type) => input_type as &dyn SpecificInputType,
            Self::Date(input_type) => input_type as &dyn SpecificInputType,
            Self::DatetimeLocal(input_type) => input_type as &dyn SpecificInputType,
            Self::Email(input_type) => input_type as &dyn SpecificInputType,
            Self::File(input_type) => input_type as &dyn SpecificInputType,
            Self::Hidden(input_type) => input_type as &dyn SpecificInputType,
            Self::Image(input_type) => input_type as &dyn SpecificInputType,
            Self::Month(input_type) => input_type as &dyn SpecificInputType,
            Self::Number(input_type) => input_type as &dyn SpecificInputType,
            Self::Password(input_type) => input_type as &dyn SpecificInputType,
            Self::Radio(input_type) => input_type as &dyn SpecificInputType,
            Self::Range(input_type) => input_type as &dyn SpecificInputType,
            Self::Reset(input_type) => input_type as &dyn SpecificInputType,
            Self::Search(input_type) => input_type as &dyn SpecificInputType,
            Self::Submit(input_type) => input_type as &dyn SpecificInputType,
            Self::Tel(input_type) => input_type as &dyn SpecificInputType,
            Self::Text(input_type) => input_type as &dyn SpecificInputType,
            Self::Time(input_type) => input_type as &dyn SpecificInputType,
            Self::Url(input_type) => input_type as &dyn SpecificInputType,
            Self::Week(input_type) => input_type as &dyn SpecificInputType,
        }
    }

    /// Defines which input type that should perform like a text input,
    /// specifically when it is interacting with JS. Note that Password
    /// is not included here since it is handled slightly differently,
    /// with placeholder characters shown rather than the underlying value.
    pub(crate) fn is_textual(&self) -> bool {
        matches!(
            *self,
            Self::Date(_) |
                Self::DatetimeLocal(_) |
                Self::Email(_) |
                Self::Hidden(_) |
                Self::Month(_) |
                Self::Number(_) |
                Self::Search(_) |
                Self::Tel(_) |
                Self::Text(_) |
                Self::Time(_) |
                Self::Url(_) |
                Self::Week(_)
        )
    }

    pub(crate) fn is_textual_or_password(&self) -> bool {
        self.is_textual() || matches!(self, Self::Password(_))
    }

    /// <https://html.spec.whatwg.org/multipage/#has-a-periodic-domain>
    pub(crate) fn has_periodic_domain(&self) -> bool {
        matches!(self, Self::Time(_))
    }

    pub(crate) fn as_str(&self) -> &str {
        match *self {
            InputType::Button(_) => "button",
            InputType::Checkbox(_) => "checkbox",
            InputType::Color(_) => "color",
            InputType::Date(_) => "date",
            InputType::DatetimeLocal(_) => "datetime-local",
            InputType::Email(_) => "email",
            InputType::File(_) => "file",
            InputType::Hidden(_) => "hidden",
            InputType::Image(_) => "image",
            InputType::Month(_) => "month",
            InputType::Number(_) => "number",
            InputType::Password(_) => "password",
            InputType::Radio(_) => "radio",
            InputType::Range(_) => "range",
            InputType::Reset(_) => "reset",
            InputType::Search(_) => "search",
            InputType::Submit(_) => "submit",
            InputType::Tel(_) => "tel",
            InputType::Text(_) => "text",
            InputType::Time(_) => "time",
            InputType::Url(_) => "url",
            InputType::Week(_) => "week",
        }
    }
}

impl TryFrom<&InputType> for InputMethodType {
    type Error = &'static str;

    fn try_from(input_type: &InputType) -> Result<Self, Self::Error> {
        match input_type {
            InputType::Color(_) => Ok(InputMethodType::Color),
            InputType::Date(_) => Ok(InputMethodType::Date),
            InputType::DatetimeLocal(_) => Ok(InputMethodType::DatetimeLocal),
            InputType::Email(_) => Ok(InputMethodType::Email),
            InputType::Month(_) => Ok(InputMethodType::Month),
            InputType::Number(_) => Ok(InputMethodType::Number),
            InputType::Password(_) => Ok(InputMethodType::Password),
            InputType::Search(_) => Ok(InputMethodType::Search),
            InputType::Tel(_) => Ok(InputMethodType::Tel),
            InputType::Text(_) => Ok(InputMethodType::Text),
            InputType::Time(_) => Ok(InputMethodType::Time),
            InputType::Url(_) => Ok(InputMethodType::Url),
            InputType::Week(_) => Ok(InputMethodType::Week),
            _ => Err("Input does not support IME."),
        }
    }
}

/// The events that a specific InputType asks its HTMLInputElement to fire after a
/// user interaction changed the element's value.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ValueChangeEvents(u8);

bitflags! {
    impl ValueChangeEvents: u8 {
        /// <https://html.spec.whatwg.org/multipage/#event-input-input>
        const Input = 1 << 0;
        /// <https://html.spec.whatwg.org/multipage/#event-input-change>
        const Change = 1 << 1;
    }
}

/// The operation that triggered `run_shared_bind_to_tree_or_moving_steps`
pub(crate) enum BindOrMoveOperation<'a> {
    BindToTree,
    /// The first value is the form owner before moving
    MovingSteps(Option<&'a HTMLFormElement>, &'a MoveContext<'a>),
}

pub(crate) trait SpecificInputType {
    fn sanitize_value(&self, _input: &HTMLInputElement, _value: &mut DOMString) {}

    fn text_input_widget(&self) -> Option<&DomRefCell<TextInputWidget>>;

    fn convert_string_to_number(&self, _value: &str) -> Option<f64> {
        None
    }

    fn convert_number_to_string(&self, _value: f64) -> Option<DOMString> {
        unreachable!("Should not have called convert_number_to_string for non-Date types")
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-input-value-string-date>
    /// This does the safe Rust part of conversion; the unsafe JS Date part
    /// is in GetValueAsDate
    fn convert_string_to_naive_datetime(&self, _value: DOMString) -> Option<OffsetDateTime> {
        None
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-input-value-date-string>
    /// This does the safe Rust part of conversion; the unsafe JS Date part
    /// is in SetValueAsDate
    fn convert_datetime_to_dom_string(&self, _value: OffsetDateTime) -> DOMString {
        unreachable!("Should not have called convert_datetime_to_string for non-Date types")
    }

    /// <https://html.spec.whatwg.org/multipage/#the-required-attribute%3Asuffering-from-being-missing>
    fn suffers_from_being_missing(
        &self,
        _no_gc: &NoGC,
        input: &HTMLInputElement,
        value: &DOMString,
    ) -> bool {
        input.Required() &&
            input.value_mode() == ValueMode::Value &&
            input.is_mutable() &&
            value.is_empty()
    }

    fn suffers_from_bad_input(&self, _value: &DOMString) -> bool {
        false
    }

    fn suffers_from_type_mismatch(&self, _input: &HTMLInputElement, _value: &DOMString) -> bool {
        false
    }

    fn value_for_shadow_dom(&self, _input: &HTMLInputElement) -> DOMString {
        DOMString::new()
    }

    /// <https://html.spec.whatwg.org/multipage/#signal-a-type-change>
    fn signal_type_change(&self, _cx: &mut js::context::JSContext, _input: &HTMLInputElement) {}

    fn legacy_pre_activation_behavior(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
    ) -> Option<InputActivationState> {
        None
    }

    fn legacy_canceled_activation_behavior(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _cache: InputActivationState,
    ) {
    }

    fn show_the_picker_if_applicable(&self, _cx: &mut JSContext, _input: &HTMLInputElement) {}

    fn select_files(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _test_paths: Option<Vec<DOMString>>,
    ) {
    }

    fn get_files(&self) -> Option<DomRoot<FileList>> {
        None
    }

    fn set_files(&self, _filelist: &FileList) {}

    fn update_shadow_tree(&self, _cx: &mut JSContext, _input: &HTMLInputElement) {}

    /// Called on the input element that `event` was dispatched at, once the dispatch is
    /// over and only if the event's default action was not prevented.
    fn handle_event(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _event: &Event,
    ) -> ValueChangeEvents {
        ValueChangeEvents::empty()
    }

    fn update_placeholder_contents(&self, _cx: &mut JSContext, _input: &HTMLInputElement) {}

    fn attribute_mutated(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _attr: AttrRef<'_>,
        _mutation: AttributeMutation,
    ) {
    }

    fn run_shared_bind_to_tree_or_moving_steps(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _operation: BindOrMoveOperation<'_>,
    ) {
    }

    fn unbind_from_tree(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _form_owner: Option<DomRoot<HTMLFormElement>>,
        _context: &UnbindContext,
    ) {
    }

    fn form_owner_changed(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _old_owner: Option<&HTMLFormElement>,
    ) {
    }

    fn update_checkedness(
        &self,
        _cx: &mut JSContext,
        _input: &HTMLInputElement,
        _checked: bool,
        _previously_checked: bool,
    ) {
    }
}

pub(crate) trait SpecificInputActivationType {
    fn activation_behavior(
        &self,
        _cx: &mut js::context::JSContext,
        _input: &HTMLInputElement,
        _event: &Event,
        _target: &EventTarget,
    ) {
    }
}
