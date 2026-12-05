/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView input method tests
mod common;

use std::rc::Rc;

use embedder_traits::InputMethodType;
use servo::{
    EmbedderControl, ImeEvent, InputEvent, JavaScriptValue, Key, KeyState, KeyboardEvent, WebView,
    WebViewBuilder,
};
use url::Url;

use crate::common::{
    ServoTest, WebViewDelegateImpl, evaluate_javascript,
    show_webview_and_wait_for_rendering_to_be_ready,
};

#[derive(Debug, Clone, PartialEq)]
enum InputMethodEvent {
    CompositionStart(String),
    CompositionUpdate(String),
    CompositionEnd(String),
    Input(String, Option<String>),
    BeforeInput(String, Option<String>),
}

struct InputMethodTest {
    servo_test: ServoTest,
    webview: WebView,
    delegate: Rc<WebViewDelegateImpl>,
}

impl InputMethodTest {
    fn new(body: &str) -> Self {
        let servo_test = ServoTest::new();
        let delegate = Rc::new(WebViewDelegateImpl::default());
        let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
            .delegate(delegate.clone())
            .url(Url::parse(format!("data:text/html,{body}").as_str()).unwrap())
            .build();
        show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "window.input_method_test_received = [];",
        )
        .expect("JS evaluation should not fail");
        Self {
            servo_test,
            webview,
            delegate,
        }
    }

    fn send_input_event(&self, event: InputEvent) {
        *self.delegate.input_event_result.borrow_mut() = None;
        self.webview.notify_input_event(event);
        self.servo_test
            .spin(move || self.delegate.input_event_result.borrow().is_none());
    }

    fn focus(&self, id: &str) {
        evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').focus();"),
        )
        .expect("JS evaluation should not fail");
    }

    fn blur(&self, id: &str) {
        evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').blur();"),
        )
        .expect("JS evaluation should not fail");
    }

    fn is_focused(&self, id: &str) -> bool {
        let value = evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.activeElement === document.getElementById('{id}')"),
        );
        let Ok(JavaScriptValue::Boolean(focused)) = value else {
            panic!("Should get a boolean from JS");
        };
        focused
    }

    fn install_event_listeners(&self, id: &str) {
        for event in &["beforeinput", "input"] {
            evaluate_javascript(
                &self.servo_test,
                self.webview.clone(),
                format!("document.getElementById('{id}').addEventListener('{event}', (event) => {{ \
                        window.input_method_test_received.push({{ name: '{event}', inputType: event.inputType, data: event.data }}); \
                    }});"),
            ).expect("JS evaluation should not fail");
        }
        for event in &["compositionstart", "compositionupdate", "compositionend"] {
            evaluate_javascript(
                &self.servo_test,
                self.webview.clone(),
                format!("document.getElementById('{id}').addEventListener('{event}', (event) => {{ \
                        window.input_method_test_received.push({{ name: '{event}', data: event.data }}); \
                    }});"),
            ).expect("JS evaluation should not fail");
        }
    }

    fn get_text_control_value(&self, id: &str) -> String {
        let value = evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').value"),
        );
        let Ok(JavaScriptValue::String(content)) = value else {
            panic!("Should get a string from JS");
        };
        content
    }

    fn get_text_control_selection(&self, id: &str) -> (usize, usize) {
        let start = evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').selectionStart"),
        );
        let Ok(JavaScriptValue::Number(start)) = start else {
            panic!("Should get a string from JS");
        };
        let end = evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').selectionEnd"),
        );
        let Ok(JavaScriptValue::Number(end)) = end else {
            panic!("Should get a string from JS");
        };
        (start as usize, end as usize)
    }

    fn set_text_control_selection(&self, id: &str, start: usize, end: usize) {
        evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            format!("document.getElementById('{id}').setSelectionRange({start}, {end})"),
        )
        .expect("JS evaluation should not fail");
    }

    fn drain_received_events(&self) -> Vec<InputMethodEvent> {
        let raw_events = evaluate_javascript(
            &self.servo_test,
            self.webview.clone(),
            "var received = window.input_method_test_received; \
            window.input_method_test_received = []; \
            received",
        )
        .expect("JS evaluation should not fail");
        let js_events = match raw_events {
            JavaScriptValue::Array(values) => values,
            _ => return Vec::new(),
        };
        js_events
            .into_iter()
            .filter_map(|js_value| {
                let JavaScriptValue::Object(mut object) = js_value else {
                    panic!("Should not put non-object into window.input_method_test_received");
                };
                let Some(JavaScriptValue::String(name)) = object.remove("name") else {
                    panic!("name should be a string");
                };
                let event = match name.as_str() {
                    "beforeinput" | "input" => {
                        let Some(JavaScriptValue::String(input_type)) = object.remove("inputType")
                        else {
                            panic!("inputType should be a string");
                        };
                        let data = match object.remove("data").unwrap() {
                            JavaScriptValue::String(data) => Some(data),
                            JavaScriptValue::Null => None,
                            _ => panic!("data should be null or a string"),
                        };
                        if name == "beforeinput" {
                            InputMethodEvent::BeforeInput(input_type, data)
                        } else {
                            InputMethodEvent::Input(input_type, data)
                        }
                    },
                    "compositionstart" | "compositionupdate" | "compositionend" => {
                        let Some(JavaScriptValue::String(data)) = object.remove("data") else {
                            panic!("data should be a string");
                        };
                        match name.as_str() {
                            "compositionstart" => InputMethodEvent::CompositionStart(data),
                            "compositionupdate" => InputMethodEvent::CompositionUpdate(data),
                            "compositionend" => InputMethodEvent::CompositionEnd(data),
                            _ => unreachable!(),
                        }
                    },
                    _ => panic!("Shouldn't receive any other event"),
                };
                Some(event)
            })
            .collect()
    }
}

#[test]
fn test_simple_composition() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "abc".to_owned(),
        Some((3, 3)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "abc");
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "r".to_owned(),
        Some((1, 1)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "r");
    test.send_input_event(InputEvent::Ime(ImeEvent::Commit("final".to_owned())));
    assert_eq!(test.get_text_control_value("my-input"), "final");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("abc".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("abc".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("abc".to_owned())),
            InputMethodEvent::BeforeInput("insertCompositionText".to_owned(), Some("r".to_owned())),
            InputMethodEvent::CompositionUpdate("r".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("r".to_owned())),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("final".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("final".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("final".to_owned())),
            InputMethodEvent::CompositionEnd("final".to_owned()),
        ]
    );
}

#[test]
fn test_attempting_to_cancel_beforeinput_composition() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" /> \
        <script> \
            document.getElementById('my-input').addEventListener('beforeinput', (event) => { \
                event.preventDefault(); \
            }); \
        </script>",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
        KeyState::Down,
        Key::Character("a".to_owned()),
    )));
    test.send_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
        KeyState::Up,
        Key::Character("a".to_owned()),
    )));
    assert!(test.get_text_control_value("my-input").is_empty());
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "abc".to_owned(),
        Some((3, 3)),
    )));
    test.send_input_event(InputEvent::Ime(ImeEvent::Commit("abcd".to_owned())));
    assert_eq!(test.get_text_control_value("my-input"), "abcd");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("insertText".to_owned(), Some("a".to_owned())),
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("abc".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("abc".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("abc".to_owned())),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("abcd".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("abcd".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("abcd".to_owned())),
            InputMethodEvent::CompositionEnd("abcd".to_owned()),
        ]
    );
}

#[test]
fn test_blurring_mid_composition() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "abc".to_owned(),
        Some((3, 3)),
    )));
    test.blur("my-input");
    assert_eq!(test.get_text_control_value("my-input"), "abc");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("abc".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("abc".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("abc".to_owned())),
            InputMethodEvent::CompositionEnd("abc".to_owned()),
        ]
    );
}

#[test]
fn test_ime_multiline_for_textarea() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <textarea id=my-text-area style=\"width: 200px; height: 200px;\">servo</textarea>",
    );
    test.focus("my-text-area");
    test.servo_test
        .spin(|| test.delegate.controls_shown.borrow().is_empty());

    let controls = test.delegate.controls_shown.borrow();
    let EmbedderControl::InputMethod(ime) = &controls[0] else {
        panic!("Expected embedder control to be an InputMethod");
    };
    assert_eq!(ime.input_method_type(), InputMethodType::Text);
    assert!(ime.multiline());
}

#[test]
fn test_commit_without_composition() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Ime(ImeEvent::Commit("hello".to_owned())));
    assert_eq!(test.get_text_control_value("my-input"), "hello");
    test.send_input_event(InputEvent::Ime(ImeEvent::Commit("世界".to_owned())));
    assert_eq!(test.get_text_control_value("my-input"), "hello世界");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("insertText".to_owned(), Some("hello".to_owned())),
            InputMethodEvent::Input("insertText".to_owned(), Some("hello".to_owned())),
            InputMethodEvent::BeforeInput("insertText".to_owned(), Some("世界".to_owned())),
            InputMethodEvent::Input("insertText".to_owned(), Some("世界".to_owned())),
        ]
    );
}

#[test]
fn test_setting_composition_cursor() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input value=\"abc\" id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.set_text_control_selection("my-input", 3, 3);
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "d".to_owned(),
        Some((0, 0)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "abcd");
    assert_eq!(test.get_text_control_selection("my-input"), (3, 3));
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "test".to_owned(),
        Some((0, 2)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "abctest");
    assert_eq!(test.get_text_control_selection("my-input"), (3, 5));
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput("insertCompositionText".to_owned(), Some("d".to_owned())),
            InputMethodEvent::CompositionUpdate("d".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("d".to_owned())),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("test".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("test".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("test".to_owned())),
        ]
    );
}

#[test]
fn test_delete_surrounding() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input value=\"ab1ce22fg\" id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");

    test.set_text_control_selection("my-input", 3, 5);
    test.send_input_event(InputEvent::Ime(ImeEvent::DeleteSurrounding {
        before: 1,
        after: 2,
    }));
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("deleteContentForward".to_owned(), None),
            InputMethodEvent::BeforeInput("deleteContentBackward".to_owned(), None),
            InputMethodEvent::Input("deleteContentForward".to_owned(), None),
            InputMethodEvent::Input("deleteContentBackward".to_owned(), None),
        ]
    );
    assert_eq!(test.get_text_control_value("my-input"), "abcefg");
    assert_eq!(test.get_text_control_selection("my-input"), (2, 4));

    test.set_text_control_selection("my-input", 3, 3);
    test.send_input_event(InputEvent::Ime(ImeEvent::DeleteSurrounding {
        before: 2,
        after: 0,
    }));
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("deleteContentBackward".to_owned(), None),
            InputMethodEvent::Input("deleteContentBackward".to_owned(), None),
        ]
    );

    assert_eq!(test.get_text_control_value("my-input"), "aefg");
    test.send_input_event(InputEvent::Ime(ImeEvent::DeleteSurrounding {
        before: 1,
        after: 1,
    }));
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("deleteContentForward".to_owned(), None),
            InputMethodEvent::BeforeInput("deleteContentBackward".to_owned(), None),
            InputMethodEvent::Input("deleteContentForward".to_owned(), None),
            InputMethodEvent::Input("deleteContentBackward".to_owned(), None),
        ]
    );

    assert_eq!(test.get_text_control_value("my-input"), "fg");
    test.send_input_event(InputEvent::Ime(ImeEvent::DeleteSurrounding {
        before: 0,
        after: 0,
    }));
    assert_eq!(test.drain_received_events().as_slice(), &[]);

    assert_eq!(test.get_text_control_value("my-input"), "fg");
    test.send_input_event(InputEvent::Ime(ImeEvent::DeleteSurrounding {
        before: 0,
        after: 2,
    }));
    assert!(test.get_text_control_value("my-input").is_empty());
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::BeforeInput("deleteContentForward".to_owned(), None),
            InputMethodEvent::Input("deleteContentForward".to_owned(), None),
        ]
    );
}

#[test]
fn test_composition_as_selection_replacement() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input value=\"abcefg\" id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.set_text_control_selection("my-input", 0, 3);
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "test".to_owned(),
        Some((4, 4)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "testefg");
    test.send_input_event(InputEvent::Ime(ImeEvent::Commit("final".to_owned())));
    assert_eq!(test.get_text_control_value("my-input"), "finalefg");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart("abc".to_owned()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("test".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("test".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("test".to_owned())),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("final".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("final".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("final".to_owned())),
            InputMethodEvent::CompositionEnd("final".to_owned()),
        ]
    );
}

#[test]
fn test_hide_during_compositionupdate() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input value=\"abc\" id=\"my-input\" /> \
        <script> \
            document.getElementById('my-input').addEventListener('compositionupdate', (event) => { \
                document.getElementById('my-input').style.display = 'none'; \
            }); \
        </script>",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.set_text_control_selection("my-input", 3, 3);
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "test".to_owned(),
        Some((4, 4)),
    )));
    assert_eq!(test.get_text_control_value("my-input"), "abc");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("test".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("test".to_owned()),
            InputMethodEvent::CompositionEnd(String::new()),
        ]
    );
}

#[test]
fn test_dismissing_ime() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Ime(ImeEvent::Dismissed));
    assert!(!test.is_focused("my-input"));
    assert!(test.drain_received_events().is_empty());
}

#[test]
fn test_dismissing_ime_during_composition() {
    let test = InputMethodTest::new(
        "<!DOCTYPE html> \
        <input id=\"my-input\" />",
    );
    test.install_event_listeners("my-input");
    test.focus("my-input");
    test.send_input_event(InputEvent::Ime(ImeEvent::Update(
        "abc".to_owned(),
        Some((3, 3)),
    )));
    test.send_input_event(InputEvent::Ime(ImeEvent::Dismissed));
    assert!(!test.is_focused("my-input"));
    assert_eq!(test.get_text_control_value("my-input"), "abc");
    assert_eq!(
        test.drain_received_events().as_slice(),
        &[
            InputMethodEvent::CompositionStart(String::new()),
            InputMethodEvent::BeforeInput(
                "insertCompositionText".to_owned(),
                Some("abc".to_owned())
            ),
            InputMethodEvent::CompositionUpdate("abc".to_owned()),
            InputMethodEvent::Input("insertCompositionText".to_owned(), Some("abc".to_owned())),
            InputMethodEvent::CompositionEnd("abc".to_owned()),
        ]
    );
}
