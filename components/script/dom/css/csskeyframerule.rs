/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLockReadGuard, ToCssWithGuard};
use style::stylesheets::CssRuleType;
use style::stylesheets::keyframes_rule::Keyframe;

use super::cssrule::{CSSRule, SpecificCSSRule};
use super::cssstyledeclaration::{
    CSSModificationAccess, CSSPropertyDeclarationBlock, CSSStyleDeclaration, CSSStyleOwner,
};
use super::cssstyleproperties::CSSStyleProperties;
use super::cssstylesheet::CSSStyleSheet;
use crate::dom::bindings::codegen::Bindings::CSSKeyframeRuleBinding::CSSKeyframeRuleMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::cssgroupingrule::CSSGroupingRule;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct CSSKeyframeRule {
    css_rule: CSSRule,
    #[ignore_malloc_size_of = "Stylo"]
    #[no_trace]
    keyframe_rule: RefCell<Arc<Locked<Keyframe>>>,
    style_declaration: MutNullableDom<CSSStyleProperties>,
}

impl CSSKeyframeRule {
    fn new_inherited(
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        keyframerule: Arc<Locked<Keyframe>>,
    ) -> CSSKeyframeRule {
        CSSKeyframeRule {
            css_rule: CSSRule::new_inherited(parent_rule, parent_stylesheet),
            keyframe_rule: RefCell::new(keyframerule),
            style_declaration: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        keyframerule: Arc<Locked<Keyframe>>,
    ) -> DomRoot<CSSKeyframeRule> {
        reflect_dom_object(
            cx,
            Box::new(CSSKeyframeRule::new_inherited(
                parent_rule,
                parent_stylesheet,
                keyframerule,
            )),
            window,
        )
    }

    pub(crate) fn update_rule(
        &self,
        keyframerule: Arc<Locked<Keyframe>>,
        guard: &SharedRwLockReadGuard,
    ) {
        if let Some(ref style_decl) = self.style_declaration.get() {
            style_decl
                .upcast::<CSSStyleDeclaration>()
                .update_property_declaration_block(
                    CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        keyframerule.read_with(guard).block.clone(),
                    ),
                );
        }
        *self.keyframe_rule.borrow_mut() = keyframerule;
    }
}

impl CSSKeyframeRuleMethods<crate::DomTypeHolder> for CSSKeyframeRule {
    /// <https://drafts.csswg.org/css-animations/#dom-csskeyframerule-style>
    fn Style(&self, cx: &mut JSContext) -> DomRoot<CSSStyleProperties> {
        self.style_declaration.or_init(|| {
            let guard = self.css_rule.shared_lock().read();
            CSSStyleProperties::new(
                cx,
                self.global().as_window(),
                CSSStyleOwner::CSSRule(
                    Dom::from_ref(self.upcast()),
                    RefCell::new(CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        self.keyframe_rule.borrow().read_with(&guard).block.clone(),
                    )),
                ),
                None,
                CSSModificationAccess::ReadWrite,
            )
        })
    }
}

impl SpecificCSSRule for CSSKeyframeRule {
    fn ty(&self) -> CssRuleType {
        CssRuleType::Keyframe
    }

    fn get_css(&self) -> DOMString {
        let guard = self.css_rule.shared_lock().read();
        self.keyframe_rule
            .borrow()
            .read_with(&guard)
            .to_css_string(&guard)
            .into()
    }
}
