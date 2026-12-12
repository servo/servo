/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;
use std::mem;

use cssparser::{Parser as CssParser, ToCss};
use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use script_bindings::reflector::reflect_dom_object;
use selectors::parser::{ParseRelative, SelectorList};
use servo_arc::Arc;
use style::selector_parser::SelectorParser;
use style::shared_lock::{Locked, SharedRwLockReadGuard, ToCssWithGuard};
use style::stylesheets::{CssRuleType, CssRules, Origin, StyleRule, StylesheetInDocument};

use super::cssrule::SpecificCSSRule;
use super::cssstyledeclaration::{
    CSSModificationAccess, CSSPropertyDeclarationBlock, CSSStyleDeclaration, CSSStyleOwner,
};
use super::cssstyleproperties::CSSStyleProperties;
use super::cssstylesheet::CSSStyleSheet;
use crate::dom::bindings::codegen::Bindings::CSSStyleRuleBinding::CSSStyleRuleMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::cssgroupingrule::CSSGroupingRule;
use crate::dom::types::CSSRule;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct CSSStyleRule {
    css_grouping_rule: CSSGroupingRule,
    #[ignore_malloc_size_of = "Stylo"]
    #[no_trace]
    style_rule: RefCell<Arc<Locked<StyleRule>>>,
    style_declaration: MutNullableDom<CSSStyleProperties>,
}

impl CSSStyleRule {
    fn new_inherited(
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        stylerule: Arc<Locked<StyleRule>>,
    ) -> CSSStyleRule {
        CSSStyleRule {
            css_grouping_rule: CSSGroupingRule::new_inherited(parent_rule, parent_stylesheet),
            style_rule: RefCell::new(stylerule),
            style_declaration: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        stylerule: Arc<Locked<StyleRule>>,
    ) -> DomRoot<CSSStyleRule> {
        reflect_dom_object(
            cx,
            Box::new(CSSStyleRule::new_inherited(
                parent_rule,
                parent_stylesheet,
                stylerule,
            )),
            window,
        )
    }

    pub(crate) fn ensure_rules(&self) -> Arc<Locked<CssRules>> {
        let lock = self.css_grouping_rule.shared_lock();
        let mut guard = lock.write();
        self.style_rule
            .borrow()
            .write_with(&mut guard)
            .rules
            .get_or_insert_with(|| CssRules::new(vec![], lock))
            .clone()
    }

    pub(crate) fn update_rule(
        &self,
        stylerule: Arc<Locked<StyleRule>>,
        guard: &SharedRwLockReadGuard,
    ) {
        if let Some(ref rules) = stylerule.read_with(guard).rules {
            self.css_grouping_rule.update_rules(rules, guard);
        }

        if let Some(ref style_decl) = self.style_declaration.get() {
            style_decl
                .upcast::<CSSStyleDeclaration>()
                .update_property_declaration_block(
                    CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        stylerule.read_with(guard).block.clone(),
                    ),
                );
        }

        *self.style_rule.borrow_mut() = stylerule;
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn block_id(&self) -> usize {
        let guard = self.css_grouping_rule.shared_lock().read();
        self.style_rule
            .borrow()
            .read_with(&guard)
            .block
            .raw_ptr()
            .as_ptr() as usize
    }
}

impl SpecificCSSRule for CSSStyleRule {
    fn ty(&self) -> CssRuleType {
        CssRuleType::Style
    }

    fn get_css(&self) -> DOMString {
        let guard = self.css_grouping_rule.shared_lock().read();
        self.style_rule
            .borrow()
            .read_with(&guard)
            .to_css_string(&guard)
            .into()
    }
}

impl CSSStyleRuleMethods<crate::DomTypeHolder> for CSSStyleRule {
    /// <https://drafts.csswg.org/cssom/#dom-cssstylerule-style>
    fn Style(&self, cx: &mut JSContext) -> DomRoot<CSSStyleProperties> {
        self.style_declaration.or_init(|| {
            let guard = self.css_grouping_rule.shared_lock().read();
            CSSStyleProperties::new(
                cx,
                self.global().as_window(),
                CSSStyleOwner::CSSRule(
                    Dom::from_ref(self.upcast()),
                    RefCell::new(CSSPropertyDeclarationBlock::PropertyDeclarationBlock(
                        self.style_rule.borrow().read_with(&guard).block.clone(),
                    )),
                ),
                None,
                CSSModificationAccess::ReadWrite,
            )
        })
    }

    /// <https://drafts.csswg.org/cssom/#dom-cssstylerule-selectortext>
    fn SelectorText(&self) -> DOMString {
        let guard = self.css_grouping_rule.shared_lock().read();
        self.style_rule
            .borrow()
            .read_with(&guard)
            .selectors
            .to_css_string()
            .into()
    }

    /// <https://drafts.csswg.org/cssom/#dom-cssstylerule-selectortext>
    fn SetSelectorText(&self, no_gc: &NoGC, value: DOMString) {
        let value = value.str();
        let Ok(mut selector) = ({
            let guard = self.css_grouping_rule.shared_lock().read();
            let sheet = self
                .css_grouping_rule
                .parent_stylesheet()
                .style_stylesheet();
            let contents = sheet.contents(&guard);
            // It's not clear from the spec if we should use the stylesheet's namespaces.
            // https://github.com/w3c/csswg-drafts/issues/1511
            let parser = SelectorParser {
                stylesheet_origin: Origin::Author,
                namespaces: &contents.namespaces,
                url_data: &contents.url_data,
                for_supports_rule: false,
            };
            let mut css_parser = CssParser::new(&value);

            let parse_relative = match self
                .upcast::<CSSRule>()
                .parent_rule()
                .map(|parent| parent.upcast::<CSSRule>().rule_type())
            {
                Some(CssRuleType::Style) => ParseRelative::ForNesting,
                Some(CssRuleType::Scope) => ParseRelative::ForScope,
                _ => ParseRelative::No,
            };
            SelectorList::parse(&parser, &mut css_parser, parse_relative)
        }) else {
            return;
        };
        self.css_grouping_rule
            .parent_stylesheet()
            .will_modify(no_gc);
        // This mirrors what we do in CSSStyleOwner::mutate_associated_block.
        let mut guard = self.css_grouping_rule.shared_lock().write();
        mem::swap(
            &mut self.style_rule.borrow().write_with(&mut guard).selectors,
            &mut selector,
        );
        self.css_grouping_rule
            .parent_stylesheet()
            .notify_invalidations(no_gc);
    }
}
