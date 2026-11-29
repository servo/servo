/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::LazyCell;

use dom_struct::dom_struct;
use html5ever::{LocalName, Namespace, ns};
use js::context::JSContext;
use js::rust::HandleObject;
use rustc_hash::FxHashMap;
use script_bindings::callback::{OwnerWindow, RootedCallback, TracedCallback};
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::{Reflector, reflect_dom_object_with_proto};
use style::attr::AttrValue;

use crate::dom::bindings::codegen::Bindings::MutationObserverBinding::MutationObserver_Binding::MutationObserverMethods;
use crate::dom::bindings::codegen::Bindings::MutationObserverBinding::{
    MutationCallback, MutationObserverInit,
};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::mutationrecord::MutationRecord;
use crate::dom::node::Node;
use crate::dom::window::Window;
use crate::event_loop::script_thread::ScriptThread;

#[dom_struct]
pub(crate) struct MutationObserver {
    reflector_: Reflector,
    callback: TracedCallback<MutationCallback>,
    creation_index: usize,
    record_queue: DomRefCell<Vec<Dom<MutationRecord>>>,
    node_list: DomRefCell<Vec<Dom<Node>>>,
    transient_node_set: DomRefCell<Vec<Dom<Node>>>,
}

pub(crate) enum Mutation<'a> {
    Attribute {
        name: LocalName,
        namespace: Namespace,
        old_value: Option<&'a AttrValue>,
    },
    CharacterData {
        old_value: atomic_refcell::AtomicRef<'a, String>,
    },
    ChildList {
        added: Option<&'a [&'a Node]>,
        removed: Option<&'a [&'a Node]>,
        prev: Option<&'a Node>,
        next: Option<&'a Node>,
    },
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct RegisteredObserver {
    pub(crate) observer: Dom<MutationObserver>,
    options: ObserverOptions,
    source_node: Option<Dom<Node>>,
}

impl RegisteredObserver {
    pub(crate) fn new(
        observer: &MutationObserver,
        options: &ObserverOptions,
        source_node: Option<&Node>,
    ) -> Self {
        RegisteredObserver {
            observer: Dom::from_ref(observer),
            options: options.clone(),
            source_node: match source_node {
                Some(source_node) => Some(Dom::from_ref(source_node)),
                None => None,
            },
        }
    }

    pub(crate) fn is_transient(&self) -> bool {
        self.source_node.is_some()
    }

    pub(crate) fn options(&self) -> &ObserverOptions {
        &self.options
    }

    pub(crate) fn source_node(&self) -> &Option<Dom<Node>> {
        &self.source_node
    }
}

#[derive(JSTraceable, MallocSizeOf, Clone)]
pub(crate) struct ObserverOptions {
    attribute_old_value: bool,
    attributes: bool,
    character_data: bool,
    character_data_old_value: bool,
    child_list: bool,
    subtree: bool,
    #[no_trace]
    attribute_filter: Vec<LocalName>,
}

impl ObserverOptions {
    pub(crate) fn subtree(&self) -> bool {
        self.subtree
    }
}

impl MutationObserver {
    fn new_with_proto(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        callback: RootedCallback<MutationCallback>,
    ) -> DomRoot<MutationObserver> {
        let boxed_observer = Box::new(MutationObserver::new_inherited(callback));
        reflect_dom_object_with_proto(cx, boxed_observer, global, proto)
    }

    fn new_inherited(callback: RootedCallback<MutationCallback>) -> MutationObserver {
        MutationObserver {
            reflector_: Reflector::new(),
            callback: callback.to_traced(),
            creation_index: ScriptThread::mutation_observers().mutation_observer_counter(),
            record_queue: DomRefCell::new(vec![]),
            node_list: DomRefCell::new(vec![]),
            transient_node_set: DomRefCell::new(vec![]),
        }
    }

    pub(crate) fn record_queue(&self) -> &DomRefCell<Vec<Dom<MutationRecord>>> {
        &self.record_queue
    }

    pub(crate) fn creation_index(&self) -> usize {
        self.creation_index
    }

    pub(crate) fn callback(&self) -> &TracedCallback<MutationCallback> {
        &self.callback
    }

    pub(crate) fn add_to_transient_node_set(&self, node: &Node) {
        self.transient_node_set
            .borrow_mut()
            .push(Dom::from_ref(node));
    }

    pub(crate) fn remove_all_transient_registered_observers(&self) {
        let transient_nodes = self
            .transient_node_set
            .borrow()
            .iter()
            .map(|node| node.as_rooted())
            .collect::<Vec<_>>();
        for node in transient_nodes {
            node.remove_transient_registered_observer(self);
        }
        self.transient_node_set.borrow_mut().clear();
    }

    /// <https://dom.spec.whatwg.org/#queueing-a-mutation-record>
    pub(crate) fn queue_a_mutation_record<'a, F>(
        cx: &mut JSContext,
        target: &Node,
        attr_type: LazyCell<Mutation<'a>, F>,
    ) where
        F: FnOnce() -> Mutation<'a>,
    {
        if !target.global().as_window().get_exists_mut_observer() {
            return;
        }
        // Step 1 Let interestedObservers be an empty map.
        let mut interested_observers: FxHashMap<DomRoot<MutationObserver>, Option<DOMString>> =
            FxHashMap::default();

        // Step 2 Let nodes be the inclusive ancestors of target.
        // Step 3 For each node in nodes ...
        for node in target.inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::No) {
            let registered = node.registered_mutation_observers();
            if registered.is_none() {
                continue;
            }

            // Step 3 ... and then for each registered of node’s registered observer list:
            for registered in &*registered.unwrap() {
                // 3.2 "1": node is not target and options["subtree"] is false
                if *node != target && !registered.options.subtree {
                    continue;
                }

                match *attr_type {
                    // 3.2 "2", "3"
                    Mutation::Attribute {
                        ref name,
                        ref namespace,
                        ref old_value,
                    } => {
                        // 3.1.2 "2": type is "attributes" and options["attributes"] either does not exist or is false
                        if !registered.options.attributes {
                            continue;
                        }
                        // 3.1.2 "3": type is "attributes", options["attributeFilter"] exists,
                        // and options["attributeFilter"] does not contain name or namespace is non-null
                        if !registered.options.attribute_filter.is_empty() {
                            if *namespace != ns!() {
                                continue;
                            }
                            if !registered
                                .options
                                .attribute_filter
                                .iter()
                                .any(|s| s == name)
                            {
                                continue;
                            }
                        }
                        // 3.2.1 Let mo be registered’s observer.
                        let mo = registered.observer.as_rooted();
                        // 3.2.2 If interestedObservers[mo] does not exist, then set interestedObservers[mo] to null.
                        if registered.options.attribute_old_value {
                            // 3.2.3 ... type is "attributes" and options["attributeOldValue"] is true ...
                            interested_observers.insert(
                                mo,
                                old_value.map(|attr_value| DOMString::from(&**attr_value)),
                            );
                        } else {
                            // 3.2.2 If interestedObservers[mo] does not exist, then set interestedObservers[mo] to null.
                            interested_observers.entry(mo).or_insert(None);
                        }
                    },
                    // 3.2 "4"
                    Mutation::CharacterData { ref old_value } => {
                        // 3.2 "4": type is "characterData" and options["characterData"] either does not exist or is false
                        if !registered.options.character_data {
                            continue;
                        }
                        // 3.2.1 Let mo be registered’s observer.
                        let mo = registered.observer.as_rooted();
                        if registered.options.character_data_old_value {
                            // 3.2.3 ... type is "characterData" and options["characterDataOldValue"] is true
                            interested_observers
                                .insert(mo, Some(DOMString::from(old_value.as_str())));
                        } else {
                            // 3.2.2 If interestedObservers[mo] does not exist, then set interestedObservers[mo] to null.
                            interested_observers.entry(mo).or_insert(None);
                        }
                    },
                    // 3.2 "5"
                    Mutation::ChildList { .. } => {
                        // 3.2 "5": type is "childList" and options["childList"] is false
                        if !registered.options.child_list {
                            continue;
                        }
                        // 3.2.1 Let mo be registered’s observer.
                        let mo = registered.observer.as_rooted();
                        // 3.2.2 If interestedObservers[mo] does not exist, then set interestedObservers[mo] to null.
                        interested_observers.entry(mo).or_insert(None);
                    },
                }
            }
        }
        let observers_are_interested = !interested_observers.is_empty();

        
        // Step 4 For each observer → mappedOldValue of interestedObservers:
        let mutation_observers = ScriptThread::mutation_observers();
        for (observer, mapped_old_value) in interested_observers {
            // Step 4.1 Let record be a new MutationRecord object ...
            let record = match *attr_type {
                Mutation::Attribute {
                    ref name,
                    ref namespace,
                    ..
                } => {
                    let namespace = if *namespace != ns!() {
                        Some(namespace)
                    } else {
                        None
                    };
                    MutationRecord::attribute_mutated(cx, target, name, namespace, mapped_old_value)
                },
                Mutation::CharacterData { .. } => {
                    MutationRecord::character_data_mutated(cx, target, mapped_old_value)
                },
                Mutation::ChildList {
                    ref added,
                    ref removed,
                    ref next,
                    ref prev,
                } => MutationRecord::child_list_mutated(cx, target, *added, *removed, *next, *prev),
            };
            // Step 4.2 Enqueue record to observer’s record queue.
            observer
                .record_queue
                .borrow_mut()
                .push(Dom::from_ref(&*record));
            // Step 4.3 Append observer to the surrounding agent’s pending mutation observers.
            mutation_observers.add_mutation_observer(&observer);
        }

        // Step 5 Queue a mutation observer microtask.
        if observers_are_interested {
          let mutation_observers = ScriptThread::mutation_observers();
          mutation_observers.queue_mutation_observer_microtask(cx);
        }
    }
}

impl MutationObserverMethods<crate::DomTypeHolder> for MutationObserver {
    /// <https://dom.spec.whatwg.org/#dom-mutationobserver-mutationobserver>
    fn Constructor(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        callback: RootedCallback<MutationCallback>,
    ) -> Fallible<DomRoot<MutationObserver>> {
        global.set_exists_mut_observer();
        let observer = MutationObserver::new_with_proto(cx, global, proto, callback);
        ScriptThread::mutation_observers().add_mutation_observer(&observer);
        Ok(observer)
    }

    /// <https://dom.spec.whatwg.org/#dom-mutationobserver-observe>
    fn Observe(&self, target: &Node, options: &MutationObserverInit) -> Fallible<()> {
        let attribute_filter: Vec<LocalName> = options
            .attributeFilter
            .iter()
            .flatten()
            .map(LocalName::from)
            .collect();
        let attribute_old_value = options.attributeOldValue.unwrap_or(false);
        let mut attributes = options.attributes.unwrap_or(false);
        let mut character_data = options.characterData.unwrap_or(false);
        let character_data_old_value = options.characterDataOldValue.unwrap_or(false);
        let child_list = options.childList;
        let subtree = options.subtree;

        // Step 1
        if (options.attributeOldValue.is_some() || options.attributeFilter.is_some()) &&
            options.attributes.is_none()
        {
            attributes = true;
        }

        // Step 2
        if options.characterDataOldValue.is_some() && options.characterData.is_none() {
            character_data = true;
        }

        // Step 3
        if !child_list && !attributes && !character_data {
            return Err(Error::Type(
                c"One of childList, attributes, or characterData must be true".into(),
            ));
        }

        // Step 4
        if attribute_old_value && !attributes {
            return Err(Error::Type(
                c"attributeOldValue is true but attributes is false".into(),
            ));
        }

        // Step 5
        if options.attributeFilter.is_some() && !attributes {
            return Err(Error::Type(
                c"attributeFilter is present but attributes is false".into(),
            ));
        }

        // Step 6
        if character_data_old_value && !character_data {
            return Err(Error::Type(
                c"characterDataOldValue is true but characterData is false".into(),
            ));
        }

        // Step 7
        let add_new_observer = {
            let mut replaced = false;

            for registered in &mut *target.registered_mutation_observers_mut() {
                if registered.observer != self || registered.is_transient() {
                    continue;
                }

                registered.options.attribute_old_value = attribute_old_value;
                registered.options.attributes = attributes;
                registered.options.character_data = character_data;
                registered.options.character_data_old_value = character_data_old_value;
                registered.options.child_list = child_list;
                registered.options.subtree = subtree;
                registered
                    .options
                    .attribute_filter
                    .clone_from(&attribute_filter);
                replaced = true;
            }

            // remove matching transient registered observers
            if replaced {
                let transient_nodes = self
                    .transient_node_set
                    .borrow()
                    .iter()
                    .map(|node| node.as_rooted())
                    .collect::<Vec<_>>();
                for node in transient_nodes {
                    node.remove_transient_registered_observer_with_source_node(self, target);
                }
            }

            !replaced
        };

        // Step 8
        if add_new_observer {
            target.add_mutation_observer(RegisteredObserver {
                observer: Dom::from_ref(self),
                options: ObserverOptions {
                    attributes,
                    attribute_old_value,
                    character_data,
                    character_data_old_value,
                    subtree,
                    attribute_filter,
                    child_list,
                },
                source_node: None,
            });

            self.node_list.borrow_mut().push(Dom::from_ref(target));
        }

        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-mutationobserver-takerecords>
    fn TakeRecords(&self) -> Vec<DomRoot<MutationRecord>> {
        let records: Vec<DomRoot<MutationRecord>> = self
            .record_queue
            .borrow()
            .iter()
            .map(|record| record.as_rooted())
            .collect();
        self.record_queue.borrow_mut().clear();
        records
    }

    /// <https://dom.spec.whatwg.org/#dom-mutationobserver-disconnect>
    fn Disconnect(&self) {
        // 1. remove registered observers
        let nodes = self
            .node_list
            .borrow()
            .iter()
            .map(|node| node.as_rooted())
            .collect::<Vec<_>>();
        for node in nodes {
            node.remove_mutation_observer(self);
        }

        // 2. remove transient registered observers
        let transient_nodes = self
            .transient_node_set
            .borrow()
            .iter()
            .map(|node| node.as_rooted())
            .collect::<Vec<_>>();
        self.transient_node_set.borrow_mut().clear();
        for node in transient_nodes {
            node.remove_transient_registered_observer(self);
        }

        // 3. Empty node list
        self.node_list.borrow_mut().clear();

        // 4. Empty record queue
        self.record_queue.borrow_mut().clear();
    }
}

impl OwnerWindow<crate::DomTypeHolder> for MutationObserver {}
