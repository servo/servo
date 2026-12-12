/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::dom::MutNullableDom;
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::shared_lock::{Locked, ToCssWithGuard};
use style::stylesheets::{CssRuleType, PositionTryRule};
use style_traits::ToCss;

use super::cssrule::{CSSRule, SpecificCSSRule};
use super::cssstylesheet::CSSStyleSheet;
use crate::dom::bindings::codegen::Bindings::CSSPositionTryRuleBinding::CSSPositionTryRuleMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::css::csspositiontrydescriptors::CSSPositionTryDescriptors;
use crate::dom::css::cssstyledeclaration::{CSSPropertyDeclarationBlock, CSSStyleDeclaration};
use crate::dom::cssgroupingrule::CSSGroupingRule;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct CSSPositionTryRule {
    css_rule: CSSRule,
    #[conditional_malloc_size_of]
    #[no_trace]
    position_try_rule: RefCell<Arc<Locked<PositionTryRule>>>,
    descriptors: MutNullableDom<CSSPositionTryDescriptors>,
}

impl CSSPositionTryRule {
    fn new_inherited(
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        positiontryrule: Arc<Locked<PositionTryRule>>,
    ) -> CSSPositionTryRule {
        CSSPositionTryRule {
            css_rule: CSSRule::new_inherited(parent_rule, parent_stylesheet),
            position_try_rule: RefCell::new(positiontryrule),
            descriptors: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        positiontryrule: Arc<Locked<PositionTryRule>>,
    ) -> DomRoot<CSSPositionTryRule> {
        reflect_dom_object(
            cx,
            Box::new(CSSPositionTryRule::new_inherited(
                parent_rule,
                parent_stylesheet,
                positiontryrule,
            )),
            window,
        )
    }

    pub(crate) fn update_rule(&self, positiontryrule: Arc<Locked<PositionTryRule>>) {
        if let Some(descriptors) = self.descriptors.get() {
            let guard = self.css_rule.shared_lock().read();
            descriptors
                .upcast::<CSSStyleDeclaration>()
                .update_property_declaration_block(
                    CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        positiontryrule.read_with(&guard).block.clone(),
                    ),
                );
        }
        *self.position_try_rule.borrow_mut() = positiontryrule;
    }
}

impl SpecificCSSRule for CSSPositionTryRule {
    fn ty(&self) -> CssRuleType {
        CssRuleType::PositionTry
    }

    fn get_css(&self) -> DOMString {
        let guard = self.css_rule.shared_lock().read();
        self.position_try_rule
            .borrow()
            .read_with(&guard)
            .to_css_string(&guard)
            .into()
    }
}

impl CSSPositionTryRuleMethods<crate::DomTypeHolder> for CSSPositionTryRule {
    /// <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontryrule-name>
    fn Name(&self) -> DOMString {
        let guard = self.css_rule.shared_lock().read();
        self.position_try_rule
            .borrow()
            .read_with(&guard)
            .name
            .to_css_string()
            .into()
    }

    /// <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontryrule-style>
    fn Style(&self, cx: &mut JSContext) -> DomRoot<CSSPositionTryDescriptors> {
        self.descriptors.or_init(|| {
            let guard = self.css_rule.shared_lock().read();
            let block = self
                .position_try_rule
                .borrow()
                .read_with(&guard)
                .block
                .clone();
            CSSPositionTryDescriptors::new(cx, self.global().as_window(), self, block)
        })
    }
}
