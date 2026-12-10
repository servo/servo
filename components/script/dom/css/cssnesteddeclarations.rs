/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLockReadGuard, ToCssWithGuard};
use style::stylesheets::{CssRuleType, NestedDeclarationsRule};

use super::cssrule::{CSSRule, SpecificCSSRule};
use super::cssstyledeclaration::{
    CSSModificationAccess, CSSPropertyDeclarationBlock, CSSStyleDeclaration, CSSStyleOwner,
};
use super::cssstyleproperties::CSSStyleProperties;
use super::cssstylesheet::CSSStyleSheet;
use crate::dom::bindings::codegen::Bindings::CSSNestedDeclarationsBinding::CSSNestedDeclarationsMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::cssgroupingrule::CSSGroupingRule;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct CSSNestedDeclarations {
    css_rule: CSSRule,
    #[ignore_malloc_size_of = "Stylo"]
    #[no_trace]
    nesteddeclarationsrule: RefCell<Arc<Locked<NestedDeclarationsRule>>>,
    style_declaration: MutNullableDom<CSSStyleProperties>,
}

impl CSSNestedDeclarations {
    pub(crate) fn new_inherited(
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        nesteddeclarationsrule: Arc<Locked<NestedDeclarationsRule>>,
    ) -> Self {
        Self {
            css_rule: CSSRule::new_inherited(parent_rule, parent_stylesheet),
            nesteddeclarationsrule: RefCell::new(nesteddeclarationsrule),
            style_declaration: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        nesteddeclarationsrule: Arc<Locked<NestedDeclarationsRule>>,
    ) -> DomRoot<Self> {
        reflect_dom_object(
            cx,
            Box::new(Self::new_inherited(
                parent_rule,
                parent_stylesheet,
                nesteddeclarationsrule,
            )),
            window,
        )
    }

    pub(crate) fn update_rule(
        &self,
        nesteddeclarationsrule: Arc<Locked<NestedDeclarationsRule>>,
        guard: &SharedRwLockReadGuard,
    ) {
        if let Some(ref style_decl) = self.style_declaration.get() {
            style_decl
                .upcast::<CSSStyleDeclaration>()
                .update_property_declaration_block(
                    CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        nesteddeclarationsrule.read_with(guard).block.clone(),
                    ),
                );
        }
        *self.nesteddeclarationsrule.borrow_mut() = nesteddeclarationsrule;
    }
}

impl SpecificCSSRule for CSSNestedDeclarations {
    fn ty(&self) -> CssRuleType {
        CssRuleType::NestedDeclarations
    }

    fn get_css(&self) -> DOMString {
        let guard = self.css_rule.shared_lock().read();
        self.nesteddeclarationsrule
            .borrow()
            .read_with(&guard)
            .to_css_string(&guard)
            .into()
    }
}

impl CSSNestedDeclarationsMethods<crate::DomTypeHolder> for CSSNestedDeclarations {
    /// <https://drafts.csswg.org/css-nesting/#dom-cssnesteddeclarations-style>
    fn Style(&self, cx: &mut JSContext) -> DomRoot<CSSStyleProperties> {
        self.style_declaration.or_init(|| {
            let guard = self.css_rule.shared_lock().read();
            CSSStyleProperties::new(
                cx,
                self.global().as_window(),
                CSSStyleOwner::CSSRule(
                    Dom::from_ref(self.upcast()),
                    RefCell::new(CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        self.nesteddeclarationsrule
                            .borrow()
                            .read_with(&guard)
                            .block
                            .clone(),
                    )),
                ),
                None,
                CSSModificationAccess::ReadWrite,
            )
        })
    }
}
