/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use dom_struct::dom_struct;
use js::context::JSContext;
use js::conversions::ToJSValConvertible;
use js::jsval::UndefinedValue;
use js::realm::CurrentRealm;
use js::rust::{HandleObject, HandleValue};
use precis_profiles::OpaqueString;
use precis_profiles::precis_core::profile::PrecisFastInvocation;
use rustc_hash::FxHashMap;
use script_bindings::cell::DomRefCell;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::reflect_weak_referenceable_dom_object_with_proto;
use servo_media::ServoMedia;
use servo_media::streams::MediaStreamType;
use servo_media::streams::registry::MediaStreamId;
use servo_media::webrtc::{
    DataChannelEvent, DataChannelId, DataChannelState, GatheringState, IceCandidate,
    IceConnectionState, SdpType, SessionDescription, SignalingState, WebRtcController,
    WebRtcSignaller,
};
use servo_url::ServoUrl;

use crate::conversions::Convert;
use crate::dom::bindings::codegen::Bindings::RTCCertificateBinding::{
    RTCCertificate, RTCCertificateExpiration,
};
use crate::dom::bindings::codegen::Bindings::RTCDataChannelBinding::RTCDataChannelInit;
use crate::dom::bindings::codegen::Bindings::RTCIceCandidateBinding::RTCIceCandidateInit;
use crate::dom::bindings::codegen::Bindings::RTCPeerConnectionBinding::{
    RTCAnswerOptions, RTCConfiguration, RTCIceConnectionState, RTCIceGatheringState,
    RTCOfferOptions, RTCPeerConnectionMethods, RTCPeerConnectionState, RTCRtpTransceiverInit,
    RTCSignalingState,
};
use crate::dom::bindings::codegen::Bindings::RTCSessionDescriptionBinding::{
    RTCSdpType, RTCSessionDescriptionInit,
};
#[cfg(feature = "subtlecrypto")]
use crate::dom::bindings::codegen::Bindings::SubtleCryptoBinding::AlgorithmIdentifier;
use crate::dom::bindings::codegen::UnionTypes::{
    MediaStreamTrackOrString, USVStringOrUSVStringSequence,
};
use crate::dom::bindings::conversions::ConversionResult;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::{Trusted, TrustedPromise};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::USVString;
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::eventtarget::EventTarget;
use crate::dom::mediastream::MediaStream;
use crate::dom::mediastreamtrack::MediaStreamTrack;
use crate::dom::promise::promisenativehandler::{Callback, PromiseNativeHandler};
use crate::dom::rtcdatachannel::RTCDataChannel;
use crate::dom::rtcdatachannelevent::RTCDataChannelEvent;
use crate::dom::rtcicecandidate::RTCIceCandidate;
use crate::dom::rtcpeerconnectioniceevent::RTCPeerConnectionIceEvent;
use crate::dom::rtcrtptransceiver::RTCRtpTransceiver;
use crate::dom::rtcsessiondescription::RTCSessionDescription;
use crate::dom::rtctrackevent::RTCTrackEvent;
use crate::dom::window::Window;
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::realms::enter_auto_realm;
use crate::tasks::task_source::SendableTaskSource;

#[dom_struct]
pub(crate) struct RTCPeerConnection {
    eventtarget: EventTarget,
    #[no_trace]
    controller: DomRefCell<Option<WebRtcController>>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-configuration>
    configuration: DomRefCell<Option<RTCConfiguration>>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-isclosed>
    is_closed: Cell<bool>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-operations>
    operations: DomRefCell<VecDeque<ChainedOperation>>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-updatenegotiationneededflagonemptychain>
    update_negotiation_needed_flag_on_empty_chain: Cell<bool>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-lastcreatedoffer>
    last_created_offer: DomRefCell<TracedDOMString>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-lastcreatedanswer>
    last_created_answer: DomRefCell<TracedDOMString>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-signalingstate>
    signaling_state: Cell<RTCSignalingState>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-iceconnectionstate>
    ice_connection_state: Cell<RTCIceConnectionState>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-icegatheringstate>
    ice_gathering_state: Cell<RTCIceGatheringState>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-connectionstate>
    connection_state: Cell<RTCPeerConnectionState>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-pendinglocaldescription>
    pending_local_description: MutNullableDom<RTCSessionDescription>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-currentlocaldescription>
    current_local_description: MutNullableDom<RTCSessionDescription>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-pendingremotedescription>
    pending_remote_description: MutNullableDom<RTCSessionDescription>,
    /// <https://w3c.github.io/webrtc-pc/#dfn-currentremotedescription>
    current_remote_description: MutNullableDom<RTCSessionDescription>,

    // Helps track state changes between the time createOffer/createAnswer
    // is called and resolved
    offer_answer_generation: Cell<u32>,
    offer_promises: DomRefCell<Vec<TracedPromise>>,
    answer_promises: DomRefCell<Vec<TracedPromise>>,
    data_channels: DomRefCell<FxHashMap<DataChannelId, Dom<RTCDataChannel>>>,
}

struct RTCSignaller {
    trusted: Trusted<RTCPeerConnection>,
    task_source: SendableTaskSource,
}

impl WebRtcSignaller for RTCSignaller {
    fn on_ice_candidate(&self, _: &WebRtcController, candidate: IceCandidate) {
        let this = self.trusted.clone();
        self.task_source.queue(task!(on_ice_candidate: move |cx| {
            let this = this.root();
            this.on_ice_candidate(cx, candidate);
        }));
    }

    fn on_negotiation_needed(&self, _: &WebRtcController) {
        let this = self.trusted.clone();
        self.task_source
            .queue(task!(on_negotiation_needed: move |cx| {
                let this = this.root();
                this.on_negotiation_needed(cx);
            }));
    }

    fn update_gathering_state(&self, state: GatheringState) {
        let this = self.trusted.clone();
        self.task_source
            .queue(task!(update_gathering_state: move |cx| {
                let this = this.root();
                this.update_gathering_state(cx, state);
            }));
    }

    fn update_ice_connection_state(&self, state: IceConnectionState) {
        let this = self.trusted.clone();
        self.task_source
            .queue(task!(update_ice_connection_state: move |cx| {
                let this = this.root();
                this.update_ice_connection_state(cx, state);
            }));
    }

    fn update_signaling_state(&self, state: SignalingState) {
        let this = self.trusted.clone();
        self.task_source
            .queue(task!(update_signaling_state: move |cx| {
                let this = this.root();
                this.update_signaling_state(cx, state);
            }));
    }

    fn on_add_stream(&self, id: &MediaStreamId, ty: MediaStreamType) {
        let this = self.trusted.clone();
        let id = *id;
        self.task_source.queue(task!(on_add_stream: move |cx| {
            let this = this.root();
            this.on_add_stream(cx, id, ty, );
        }));
    }

    fn on_data_channel_event(
        &self,
        channel: DataChannelId,
        event: DataChannelEvent,
        _: &WebRtcController,
    ) {
        // XXX(ferjm) get label and options from channel properties.
        let this = self.trusted.clone();
        self.task_source
            .queue(task!(on_data_channel_event: move |cx| {
                let this = this.root();
                let global = this.global();
                let mut realm = enter_auto_realm(cx, &*global);
                this.on_data_channel_event(&mut realm.current_realm(), channel, event);
            }));
    }

    fn close(&self) {
        // do nothing
    }
}

impl RTCPeerConnection {
    pub(crate) fn new_inherited() -> RTCPeerConnection {
        RTCPeerConnection {
            eventtarget: EventTarget::new_inherited(),
            controller: DomRefCell::new(None),
            configuration: DomRefCell::new(None),
            is_closed: Cell::new(false),
            operations: DomRefCell::new(VecDeque::new()),
            update_negotiation_needed_flag_on_empty_chain: Cell::new(false),
            last_created_offer: DomRefCell::new(TracedDOMString::default()),
            last_created_answer: DomRefCell::new(TracedDOMString::default()),
            signaling_state: Cell::new(RTCSignalingState::Stable),
            ice_connection_state: Cell::new(RTCIceConnectionState::New),
            ice_gathering_state: Cell::new(RTCIceGatheringState::New),
            connection_state: Cell::new(RTCPeerConnectionState::New),
            pending_local_description: MutNullableDom::new(None),
            current_local_description: MutNullableDom::new(None),
            pending_remote_description: MutNullableDom::new(None),
            current_remote_description: MutNullableDom::new(None),
            offer_answer_generation: Cell::new(0),
            offer_promises: DomRefCell::new(vec![]),
            answer_promises: DomRefCell::new(vec![]),
            data_channels: DomRefCell::new(FxHashMap::default()),
        }
    }

    fn new(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
    ) -> DomRoot<RTCPeerConnection> {
        let peer_connection = reflect_weak_referenceable_dom_object_with_proto(
            cx,
            Rc::new(RTCPeerConnection::new_inherited()),
            window,
            proto,
        );
        let signaller = peer_connection.make_signaller();
        *peer_connection.controller.safe_borrow_mut(cx) =
            Some(ServoMedia::get().create_webrtc(signaller));
        peer_connection
    }

    /// <https://w3c.github.io/webrtc-pc/#chain-an-asynchronous-operation>
    fn chain_operation(&self, cx: &mut CurrentRealm, operation: Operation) -> RootedPromise {
        // Step 1. Let connection be the RTCPeerConnection object.

        // Step 2. If connection.[[IsClosed]] is true, return a promise rejected with a newly
        // created InvalidStateError.
        if self.is_closed.get() {
            let promise = Promise::new_in_realm(cx);
            promise.reject_error(cx, Error::InvalidState(Some("Connection is closed".into())));
            return promise;
        }

        // Step 3. Let operation be the operation to be chained.

        // Step 4. Let p be a new promise.
        let promise = Promise::new_in_realm(cx);

        // Prepare promise handlers performing Step 7.4, and append them to p.
        rooted!(&in(cx) let mut chained_promise_fulfillment_handler =
            Some(ChainedPromiseHandler {
                connection: Dom::from_ref(self),
            })
        );
        rooted!(&in(cx) let mut chained_promise_rejection_handler =
            Some(ChainedPromiseHandler {
                connection: Dom::from_ref(self),
            })
        );
        let chained_promise_handler = PromiseNativeHandler::new(
            cx,
            &self.global(),
            chained_promise_fulfillment_handler
                .take()
                .map(|handler| Box::new(handler) as Box<_>),
            chained_promise_rejection_handler
                .take()
                .map(|handler| Box::new(handler) as Box<_>),
        );
        promise.append_native_handler(cx, &chained_promise_handler);

        // Prepare promise handlers performing Step 7.1 to 7.3, for the promise returned by the
        // operation.
        rooted!(&in(cx) let mut operation_promise_fulfillment_handler =
            Some(OperationPromiseFulfillmentHandler {
                connection: Dom::from_ref(self),
                promise: promise.to_traced(),
            })
        );
        rooted!(&in(cx) let mut operation_promise_rejection_handler =
            Some(OperationPromiseRejectionHandler {
                connection: Dom::from_ref(self),
                promise: promise.to_traced(),
            })
        );
        let operation_promise_handler = PromiseNativeHandler::new(
            cx,
            &self.global(),
            operation_promise_fulfillment_handler
                .take()
                .map(|handler| Box::new(handler) as Box<_>),
            operation_promise_rejection_handler
                .take()
                .map(|handler| Box::new(handler) as Box<_>),
        );

        // Step 5. Append operation to [[Operations]].
        self.operations
            .safe_borrow_mut(cx.no_gc())
            .push_back(ChainedOperation {
                connection: Dom::from_ref(self),
                operation,
                promise_handler: Dom::from_ref(&operation_promise_handler),
            });

        // Step 6. If the length of [[Operations]] is exactly 1, execute operation.
        //
        // NOTE: The operation moved into [[Operations]] in Step 5. To execute it, we retrieve it
        // back from [[Operations]].
        let operations = self.operations.borrow();
        if operations.len() == 1 &&
            let Some(operation) = operations.front().map(|operation| operation.root())
        {
            operation.execute(cx);
        }

        // Step 7 is implemented as OperationPromiseFulfillmentHandler,
        // OperationPromiseRejectionHandler and ChainedPromiseHandler.

        // Step 8. Return p.
        promise
    }

    /// <https://w3c.github.io/webrtc-pc/#set-the-configuration>
    fn set_configuration(
        &self,
        cx: &mut JSContext,
        mut configuration: RTCConfiguration,
    ) -> ErrorResult {
        // Step 1. Let connection be the target RTCPeerConnection object.

        // Step 2. Let oldConfig be connection.[[Configuration]].
        // Step 3. If oldConfig is not null, run the following steps, and if any of them fail, throw
        // an InvalidModificationError:
        if let Some(old_config) = &*self.configuration.borrow() {
            // TODO:
            // Step 3.1. If the length of configuration.certificates is different from the length of
            // oldConfig.certificates, fail.
            // Step 3.2. Let index be 0.
            // Step 3.3. While index is less than the length of configuration.certificates, run the
            // following steps:
            // Step 3.3.1. If the ECMAScript object represented by the value of
            // configuration.certificates at index is not the same as the ECMAScript object
            // represented by the value of oldConfig.certificates at index, then fail.
            // Step 3.3.2. Increment index by 1.

            // Step 3.4. If the value of configuration.bundlePolicy differs from
            // oldConfig.bundlePolicy, then fail.
            if configuration.bundlePolicy != old_config.bundlePolicy {
                return Err(Error::InvalidModification(Some(
                    "Invalid modification of bundlePolicy".into(),
                )));
            }

            // Step 3.5. If the value of configuration.rtcpMuxPolicy differs from
            // oldConfig.rtcpMuxPolicy, then fail.
            if configuration.rtcpMuxPolicy != old_config.rtcpMuxPolicy {
                return Err(Error::InvalidModification(Some(
                    "Invalid modification of rtcpMuxPolicy".into(),
                )));
            }

            // Step 3.6. If the value of configuration.iceCandidatePoolSize differs from
            // oldConfig.iceCandidatePoolSize, and setLocalDescription has already been called, then
            // fail.
            // FIXME: Track whether setLocalDescription has already been called.
            if configuration.iceCandidatePoolSize != old_config.iceCandidatePoolSize {
                return Err(Error::InvalidModification(Some(
                    "Invalid modification of iceCandidatePoolSize".into(),
                )));
            }
        }

        // Step 4. Let iceServers be configuration.iceServers.
        let ice_servers = &mut configuration.iceServers;

        // TODO:
        // Step 5. Truncate iceServers to the maximum number of supported elements.

        // Step 6. For each server in iceServers, run the following steps:
        for server in ice_servers {
            // Step 6.1. Let urls be server.urls.
            let urls = &mut server.urls;

            // Step 6.2. If urls is a string, set urls to a list consisting of just that string.
            if let USVStringOrUSVStringSequence::USVString(url) = urls {
                *urls = USVStringOrUSVStringSequence::USVStringSequence(vec![std::mem::take(url)]);
            }

            // Step 6.3. If urls is empty, throw a "SyntaxError" DOMException.
            if let USVStringOrUSVStringSequence::USVStringSequence(urls) = urls &&
                urls.is_empty()
            {
                return Err(Error::Syntax(Some(
                    "An ICE server has an empty url list".into(),
                )));
            }

            // Step 6.4. For each url in urls, run the validate an ICE server URL algorithm on url.
            let USVStringOrUSVStringSequence::USVStringSequence(urls) = urls else {
                unreachable!("Guaranteed by Step 6.2");
            };
            for url in urls {
                validate_ice_server_url(
                    url,
                    server
                        .username
                        .as_ref()
                        .map(|username| username.str())
                        .as_deref(),
                    server
                        .credential
                        .as_ref()
                        .map(|username| username.str())
                        .as_deref(),
                )?;
            }
        }

        // TODO:
        // Step 7. Set the ICE Agent's ICE transports setting to the value of
        // configuration.iceTransportPolicy. As defined in [RFC9429] (section 4.1.18.), if the new
        // ICE transports setting changes the existing setting, no action will be taken until the
        // next gathering phase. If a script wants this to happen immediately, it should do an ICE
        // restart.
        //
        // Step 8. Set the ICE Agent's prefetched ICE candidate pool size as defined in [RFC9429]
        // (section 3.5.4. and section 4.1.1.) to the value of configuration.iceCandidatePoolSize.
        // If the new ICE candidate pool size changes the existing setting, this may result in
        // immediate gathering of new pooled candidates, or discarding of existing pooled
        // candidates, as defined in [RFC9429] (section 4.1.18.).
        //
        // Step 9. Set the ICE Agent's ICE servers list to iceServers.
        // As defined in [RFC9429] (section 4.1.18.), if a new list of servers replaces the ICE
        // Agent's existing ICE servers list, no action will be taken until the next gathering
        // phase. If a script wants this to happen immediately, it should do an ICE restart.
        // However, if the ICE candidate pool has a nonzero size, any existing pooled candidates
        // will be discarded, and new candidates will be gathered from the new servers.

        // Step 10. Store configuration in the [[Configuration]] internal slot.
        *self.configuration.safe_borrow_mut(cx.no_gc()) = Some(configuration);

        Ok(())
    }

    pub(crate) fn get_webrtc_controller(&self) -> &DomRefCell<Option<WebRtcController>> {
        &self.controller
    }

    fn make_signaller(&self) -> Box<dyn WebRtcSignaller> {
        let trusted = Trusted::new(self);
        Box::new(RTCSignaller {
            trusted,
            task_source: self.global().task_manager().networking_task_source().into(),
        })
    }

    fn on_ice_candidate(&self, cx: &mut JSContext, candidate: IceCandidate) {
        if self.is_closed.get() {
            return;
        }
        let candidate = RTCIceCandidate::new(
            cx,
            self.global().as_window(),
            candidate.candidate.into(),
            None,
            Some(candidate.sdp_mline_index as u16),
            None,
        );
        let event = RTCPeerConnectionIceEvent::new(
            cx,
            self.global().as_window(),
            atom!("icecandidate"),
            Some(&candidate),
            None,
            true,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    fn on_negotiation_needed(&self, cx: &mut JSContext) {
        if self.is_closed.get() {
            return;
        }
        let event = Event::new(
            cx,
            &self.global(),
            atom!("negotiationneeded"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    fn on_add_stream(&self, cx: &mut JSContext, id: MediaStreamId, ty: MediaStreamType) {
        if self.is_closed.get() {
            return;
        }
        let track = MediaStreamTrack::new(cx, &self.global(), id, ty);
        let event = RTCTrackEvent::new(
            cx,
            self.global().as_window(),
            atom!("track"),
            false,
            false,
            &track,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    fn on_data_channel_event(
        &self,
        cx: &mut CurrentRealm,
        channel_id: DataChannelId,
        event: DataChannelEvent,
    ) {
        if self.is_closed.get() {
            return;
        }

        match event {
            DataChannelEvent::NewChannel => {
                let channel = RTCDataChannel::new(
                    cx,
                    &self.global(),
                    self,
                    USVString::from(String::new()),
                    &RTCDataChannelInit::empty(),
                    Some(channel_id),
                );

                let event = RTCDataChannelEvent::new(
                    cx,
                    self.global().as_window(),
                    atom!("datachannel"),
                    false,
                    false,
                    &channel,
                );
                event.upcast::<Event>().fire(cx, self.upcast());
            },
            _ => {
                let channel: DomRoot<RTCDataChannel> =
                    if let Some(channel) = self.data_channels.borrow().get(&channel_id) {
                        DomRoot::from_ref(&**channel)
                    } else {
                        warn!(
                            "Got an event for an unregistered data channel {:?}",
                            channel_id
                        );
                        return;
                    };

                match event {
                    DataChannelEvent::Open => channel.on_open(cx),
                    DataChannelEvent::Close => channel.on_close(cx),
                    DataChannelEvent::Error(error) => channel.on_error(cx, error),
                    DataChannelEvent::OnMessage(message) => channel.on_message(cx, message),
                    DataChannelEvent::StateChange(state) => channel.on_state_change(cx, state),
                    DataChannelEvent::NewChannel => unreachable!(),
                }
            },
        };
    }

    pub(crate) fn register_data_channel(&self, id: DataChannelId, channel: &RTCDataChannel) {
        if self
            .data_channels
            .borrow_mut()
            .insert(id, Dom::from_ref(channel))
            .is_some()
        {
            warn!("Data channel already registered {:?}", id);
        }
    }

    pub(crate) fn unregister_data_channel(&self, id: &DataChannelId) {
        self.data_channels.borrow_mut().remove(id);
    }

    /// <https://www.w3.org/TR/webrtc/#update-ice-gathering-state>
    fn update_gathering_state(&self, cx: &mut JSContext, state: GatheringState) {
        // step 1
        if self.is_closed.get() {
            return;
        }

        // step 2 (state derivation already done by gstreamer)
        let state: RTCIceGatheringState = state.convert();

        // step 3
        if state == self.ice_gathering_state.get() {
            return;
        }

        // step 4
        self.ice_gathering_state.set(state);

        // step 5
        let event = Event::new(
            cx,
            &self.global(),
            atom!("icegatheringstatechange"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
        );
        event.upcast::<Event>().fire(cx, self.upcast());

        // step 6
        if state == RTCIceGatheringState::Complete {
            let event = RTCPeerConnectionIceEvent::new(
                cx,
                self.global().as_window(),
                atom!("icecandidate"),
                None,
                None,
                true,
            );
            event.upcast::<Event>().fire(cx, self.upcast());
        }
    }

    /// <https://www.w3.org/TR/webrtc/#update-ice-connection-state>
    fn update_ice_connection_state(&self, cx: &mut JSContext, state: IceConnectionState) {
        // step 1
        if self.is_closed.get() {
            return;
        }

        // step 2 (state derivation already done by gstreamer)
        let state: RTCIceConnectionState = state.convert();

        // step 3
        if state == self.ice_connection_state.get() {
            return;
        }

        // step 4
        self.ice_connection_state.set(state);

        // step 5
        let event = Event::new(
            cx,
            &self.global(),
            atom!("iceconnectionstatechange"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    fn update_signaling_state(&self, cx: &mut JSContext, state: SignalingState) {
        if self.is_closed.get() {
            return;
        }

        let state: RTCSignalingState = state.convert();

        if state == self.signaling_state.get() {
            return;
        }

        self.signaling_state.set(state);

        let event = Event::new(
            cx,
            &self.global(),
            atom!("signalingstatechange"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
        );
        event.upcast::<Event>().fire(cx, self.upcast());
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-creating-an-offer>
    fn create_offer(
        &self,
        cx: &mut CurrentRealm,
        promise_handler: &PromiseNativeHandler,
    ) -> RootedPromise {
        // Step 1. If connection.[[SignalingState]] is neither "stable" nor "have-local-offer",
        // return a promise rejected with a newly created InvalidStateError.
        if !matches!(
            self.signaling_state.get(),
            RTCSignalingState::Stable | RTCSignalingState::Have_local_offer
        ) {
            let promise = Promise::new_in_realm(cx);
            promise.append_native_handler(cx, promise_handler);
            promise.reject_error(cx,Error::InvalidState(Some(
                "The connection.[[SignalingState]] is neither \"stable\" nor \"have-local-offer\""
                    .into()
            )));
            return promise;
        }

        // Step 2. Let p be a new promise.
        let promise = Promise::new_in_realm(cx);
        promise.append_native_handler(cx, promise_handler);

        // Step 3. In parallel, begin the in-parallel steps to create an offer given connection and
        // p.
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::new(&promise);
        self.global().task_manager().networking_task_source().queue(
            task!(create_offer_in_parallel: move |cx| {
                let connection = trusted_connection.root();
                let promise = trusted_promise.root(cx);
                connection.create_offer_in_parallel(cx, promise);
            }),
        );

        // Step 4. Return p.
        promise
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-in-parallel-steps-to-create-an-offer>
    fn create_offer_in_parallel(&self, _cx: &mut JSContext, promise: RootedPromise) {
        // TODO:
        // Step 1. If connection was not constructed with a set of certificates, and one has not yet
        // been generated, wait for it to be generated.
        // Step 2. Inspect the offerer's system state to determine the currently available resources
        // as necessary for generating the offer, as described in [RFC9429] (section 4.1.8.).
        // Step 3. If this inspection failed for any reason, reject p with a newly created
        // OperationError and abort these steps.

        // Step 4. Queue a task that runs the final steps to create an offer given connection and p.
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::new(&promise);
        self.global().task_manager().networking_task_source().queue(
            task!(create_offer_final: move |cx| {
                let connection = trusted_connection.root();
                let promise = trusted_promise.root(cx);
                connection.create_offer_final(cx, promise);
            }),
        );
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-final-steps-to-create-an-offer>
    fn create_offer_final(&self, cx: &mut JSContext, promise: RootedPromise) {
        // Step 1. If connection.[[IsClosed]] is true, then abort these steps.
        if self.is_closed.get() {
            return;
        }

        // TODO:
        // Step 2. If connection was modified in such a way that additional inspection of the
        // offerer's system state is necessary, then in parallel begin the in-parallel steps to
        // create an offer again, given connection and p, and abort these steps.

        // Step 3. Given the information that was obtained from previous inspection, the current
        // state of connection and its RTCRtpTransceivers, generate an SDP offer, sdpString, as
        // described in [RFC9429] (section 5.2.).
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::from(&promise);
        let networking_task_source = self
            .global()
            .task_manager()
            .networking_task_source()
            .to_sendable();
        self.controller
            .safe_borrow_mut(cx)
            .as_ref()
            .expect("RTCPeerConnection should have a WebRtcController")
            .create_offer(Box::new(move |session_description| {
                networking_task_source.queue(task!(created_offer_at_backend: move |cx| {
                    let connection = trusted_connection.root();
                    let promise = trusted_promise.root(cx);

                    // TODO: Sub-steps of Step 3.

                    // Step 4. Let offer be a newly created RTCSessionDescriptionInit dictionary
                    // with its type member initialized to the string "offer" and its sdp member
                    // initialized to sdpString.
                    let offer = RTCSessionDescriptionInit {
                        type_: RTCSdpType::Offer,
                        sdp: session_description.sdp.clone().into(),
                    };

                    // Step 5. Set the [[LastCreatedOffer]] internal slot to sdpString.
                    *connection.last_created_offer.safe_borrow_mut(cx) =
                        session_description.sdp.into();

                    // Step 6. Resolve p with offer.
                    promise.resolve_native(cx, &offer);
                }))
            }));
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-creating-an-answer>
    fn create_answer(
        &self,
        cx: &mut CurrentRealm,
        promise_handler: &PromiseNativeHandler,
    ) -> RootedPromise {
        // Step 1. If connection.[[SignalingState]] is neither "have-remote-offer" nor
        // "have-local-pranswer", return a promise rejected with a newly created InvalidStateError.
        if !matches!(
            self.signaling_state.get(),
            RTCSignalingState::Have_remote_offer | RTCSignalingState::Have_local_pranswer
        ) {
            let promise = Promise::new_in_realm(cx);
            promise.append_native_handler(cx, promise_handler);
            promise.reject_error(
                cx,
                Error::InvalidState(Some(
                    "The connection.[[SignalingState]] is neither \"Have_remote_offer\" nor \
                    \"have-local-pranswer\""
                        .into(),
                )),
            );
            return promise;
        }

        // Step 2. Let p be a new promise.
        let promise = Promise::new_in_realm(cx);
        promise.append_native_handler(cx, promise_handler);

        // Step 3. In parallel, begin the in-parallel steps to create an answer given connection and
        // p.
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::new(&promise);
        self.global().task_manager().networking_task_source().queue(
            task!(create_answer_in_parallel: move |cx| {
                let connection = trusted_connection.root();
                let promise = trusted_promise.root(cx);
                connection.create_answer_in_parallel(cx, promise);
            }),
        );

        // Step 4. Return p.
        promise
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-in-parallel-steps-to-create-an-answer>
    fn create_answer_in_parallel(&self, _cx: &mut JSContext, promise: RootedPromise) {
        // TODO:
        // Step 1. If connection was not constructed with a set of certificates, and one has not yet
        // been generated, wait for it to be generated.
        // Step 2. Inspect the answerer's system state to determine the currently available
        // resources as necessary for generating the answer, as described in [RFC9429] (section
        // 4.1.9.).
        // Step 3. If this inspection failed for any reason, reject p with a newly created
        // OperationError and abort these steps.

        // Step 4. Queue a task that runs the final steps to create an answer given p.
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::new(&promise);
        self.global().task_manager().networking_task_source().queue(
            task!(create_answer_final: move |cx| {
                let connection = trusted_connection.root();
                let promise = trusted_promise.root(cx);
                connection.create_answer_final(cx, promise);
            }),
        );
    }

    /// <https://w3c.github.io/webrtc-pc/#dfn-final-steps-to-create-an-answer>
    fn create_answer_final(&self, cx: &mut JSContext, promise: RootedPromise) {
        // Step 1. If connection.[[IsClosed]] is true, then abort these steps.
        if self.is_closed.get() {
            return;
        }

        // TODO:
        // Step 2. If connection was modified in such a way that additional inspection of the
        // answerer's system state is necessary, then in parallel begin the in-parallel steps to
        // create an answer again given connection and p, and abort these steps.

        // Step 3. Given the information that was obtained from previous inspection and the current
        // state of connection and its RTCRtpTransceivers, generate an SDP answer, sdpString, as
        // described in [RFC9429] (section 5.3.).
        let trusted_connection = Trusted::new(self);
        let trusted_promise = TrustedPromise::from(&promise);
        let networking_task_source = self
            .global()
            .task_manager()
            .networking_task_source()
            .to_sendable();
        self.controller
            .safe_borrow_mut(cx)
            .as_ref()
            .expect("RTCPeerConnection should have a WebRtcController")
            .create_answer(Box::new(move |session_description| {
                networking_task_source.queue(task!(created_answer_at_backend: move |cx| {
                    let connection = trusted_connection.root();
                    let promise = trusted_promise.root(cx);

                    // TODO: Sub-steps of Step 3.

                    // Step 4. Let answer be a newly created RTCSessionDescriptionInit dictionary
                    // with its type member initialized to the string "answer" and its sdp member
                    // initialized to sdpString.
                    let answer = RTCSessionDescriptionInit {
                        type_: RTCSdpType::Answer,
                        sdp: session_description.sdp.clone().into(),
                    };

                    // Step 5. Set the [[LastCreatedAnswer]] internal slot to sdpString.
                    *connection.last_created_answer.safe_borrow_mut(cx) =
                        session_description.sdp.into();

                    // Step 6. Resolve p with answer.
                    promise.resolve_native(cx, &answer);
                }))
            }));
    }
}

impl RTCPeerConnectionMethods<crate::DomTypeHolder> for RTCPeerConnection {
    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        configuration: &RTCConfiguration,
    ) -> Fallible<DomRoot<RTCPeerConnection>> {
        // Step 1. If any of the steps enumerated below fails for a reason not specified here, throw
        // an UnknownError with the message attribute set to an appropriate description.

        // Step 2. Let connection be a newly created RTCPeerConnection object.
        let connection = RTCPeerConnection::new(cx, window, proto);

        // TODO:
        // Step 3. Let connection have a [[DocumentOrigin]] internal slot, initialized to the
        // relevant settings object's origin.

        // Step 4. Let configuration be the method's first argument.

        // TODO:
        // Step 5. If the certificates value in configuration is non-empty, run the following steps
        // for each certificate in certificates:
        // Step 5.1. If the value of certificate.expires is less than the current time, throw an
        // InvalidAccessError.
        // Step 5.2. If certificate.[[Origin]] is not same origin with
        // connection.[[DocumentOrigin]], throw an InvalidAccessError.
        // Step 5.3. Store certificate.
        // Step 6. Else, generate one or more new RTCCertificate instances with this
        // RTCPeerConnection instance and store them. This MAY happen asynchronously and the value
        // of certificates remains undefined for the subsequent steps. As noted in Section 4.3.2.3
        // of [RFC8826], WebRTC utilizes self-signed rather than Public Key Infrastructure (PKI)
        // certificates, so that the expiration check is to ensure that keys are not used
        // indefinitely and additional certificate checks are unnecessary.
        // Step 7. Initialize connection's ICE Agent.

        // Step 8. Let connection have a [[Configuration]] internal slot, initialized to null. Set
        // the configuration specified by configuration.
        //
        // NOTE: Internal slots are initialized by `RTCPeerConnection::new` in Step 2.
        connection.set_configuration(cx, configuration.clone())?;

        // TODO: The list of internal slots is incomplete.
        // Step 9. Let connection have an [[IsClosed]] internal slot, initialized to false.
        // Step 10. Let connection have a [[NegotiationNeeded]] internal slot, initialized to false.
        // Step 11. Let connection have an [[SctpTransport]] internal slot, initialized to null.
        // Step 12. Let connection have an [[LastStableStateSctpTransport]] internal slot,
        // initialized to null.
        // Step 13. Let connection have a [[DataChannels]] internal slot, initialized to an empty
        // ordered set.
        // Step 14. Let connection have an [[Operations]] internal slot, representing an operations
        // chain, initialized to an empty list.
        // Step 15. Let connection have a [[UpdateNegotiationNeededFlagOnEmptyChain]] internal slot,
        // initialized to false.
        // Step 16. Let connection have an [[LastCreatedOffer]] internal slot, initialized to "".
        // Step 17. Let connection have an [[LastCreatedAnswer]] internal slot, initialized to "".
        // Step 18. Let connection have an [[EarlyCandidates]] internal slot, initialized to an
        // empty list.
        // Step 19. Let connection have an [[SignalingState]] internal slot, initialized to
        // "stable".
        // Step 20. Let connection have an [[IceConnectionState]] internal slot, initialized to
        // "new".
        // Step 21. Let connection have an [[IceGatheringState]] internal slot, initialized to
        // "new".
        // Step 22. Let connection have an [[ConnectionState]] internal slot, initialized to "new".
        // Step 23. Let connection have a [[PendingLocalDescription]] internal slot, initialized to
        // null.
        // Step 24. Let connection have a [[CurrentLocalDescription]] internal slot, initialized to
        // null.
        // Step 25. Let connection have a [[PendingRemoteDescription]] internal slot, initialized to
        // null.
        // Step 26. Let connection have a [[CurrentRemoteDescription]] internal slot, initialized to
        // null.
        // Step 27. Let connection have a [[LocalIceCredentialsToReplace]] internal slot,
        // initialized to an empty set.
        //
        // NOTE: Internal slots are initialized by `RTCPeerConnection::new` in Step 2.

        // Step 28. Return connection.
        Ok(connection)
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-addicecandidate>
    fn AddIceCandidate(
        &self,
        current_realm: &mut CurrentRealm,
        candidate: &RTCIceCandidateInit,
    ) -> RootedPromise {
        let p = Promise::new_in_realm(current_realm);
        if candidate.sdpMid.is_none() && candidate.sdpMLineIndex.is_none() {
            p.reject_error(
                current_realm,
                Error::Type(c"one of sdpMid and sdpMLineIndex must be set".to_owned()),
            );
            return p;
        }

        // XXXManishearth add support for sdpMid
        if candidate.sdpMLineIndex.is_none() {
            p.reject_error(
                current_realm,
                Error::Type(c"servo only supports sdpMLineIndex right now".to_owned()),
            );
            return p;
        }

        // XXXManishearth this should be enqueued
        // https://w3c.github.io/webrtc-pc/#enqueue-an-operation

        self.controller
            .safe_borrow_mut(current_realm.no_gc())
            .as_ref()
            .unwrap()
            .add_ice_candidate(IceCandidate {
                sdp_mline_index: candidate.sdpMLineIndex.unwrap() as u32,
                candidate: candidate.candidate.to_string(),
            });

        // XXXManishearth add_ice_candidate should have a callback
        p.resolve_native(current_realm, &());
        p
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-createoffer>
    fn CreateOffer(&self, cx: &mut CurrentRealm, _options: &RTCOfferOptions) -> RootedPromise {
        // Step 1. Let connection be the RTCPeerConnection object on which the method was invoked.

        // Step 2. If connection.[[IsClosed]] is true, return a promise rejected with a newly
        // created InvalidStateError.
        if self.is_closed.get() {
            let promise = Promise::new_in_realm(cx);
            promise.reject_error(cx, Error::InvalidState(Some("Connection is closed".into())));
            return promise;
        }

        // Step 3. Return the result of chaining the result of creating an offer with connection to
        // connection's operations chain.
        self.chain_operation(cx, Operation::CreateOffer)
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-createanswer>
    fn CreateAnswer(&self, cx: &mut CurrentRealm, _options: &RTCAnswerOptions) -> RootedPromise {
        // Step 1. Let connection be the RTCPeerConnection object on which the method was invoked.

        // Step 2. If connection.[[IsClosed]] is true, return a promise rejected with a newly
        // created InvalidStateError.
        if self.is_closed.get() {
            let promise = Promise::new_in_realm(cx);
            promise.reject_error(cx, Error::InvalidState(Some("Connection is closed".into())));
            return promise;
        }

        // Step 3. Return the result of chaining the result of creating an answer with connection to
        // connection's operations chain.
        self.chain_operation(cx, Operation::CreateAnswer)
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-setlocaldescription>
    fn SetLocalDescription(
        &self,
        current_realm: &mut CurrentRealm,
        desc: &RTCSessionDescriptionInit,
    ) -> RootedPromise {
        // XXXManishearth validate the current state
        let p = Promise::new_in_realm(current_realm);
        let this = Trusted::new(self);
        let desc: SessionDescription = desc.convert();
        let trusted_promise = TrustedPromise::from(&p);
        let task_source = self
            .global()
            .task_manager()
            .networking_task_source()
            .to_sendable();
        self.controller
            .borrow()
            .as_ref()
            .unwrap()
            .set_local_description(
                desc.clone(),
                Box::new(move || {
                    task_source.queue(task!(local_description_set: move |current_realm| {
                        // XXXManishearth spec actually asks for an intricate
                        // dance between pending/current local/remote descriptions
                        let this = this.root();
                        let desc = desc.convert();
                        let desc = RTCSessionDescription::new(
                            current_realm,
                            this.global().as_window(),
                            None,
                            desc.type_,
                            desc.sdp,
                        );
                        this.current_local_description.set(Some(&desc));
                        trusted_promise.root(current_realm).resolve_native(current_realm, &())
                    }));
                }),
            );

        // FIXME: Remove this promise rejection when implementing the backend part of this method.
        p.reject_error(
            current_realm,
            Error::NotSupported(Some("Not supported this method".into())),
        );

        p
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-localdescription>
    fn GetLocalDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The localDescription attribute MUST return the local description.
        //
        // The local description is [[PendingLocalDescription]] if it is not null, otherwise it is
        // [[CurrentLocalDescription]].
        self.pending_local_description
            .get()
            .or_else(|| self.current_local_description.get())
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-currentlocaldesc>
    fn GetCurrentLocalDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The currentLocalDescription attribute MUST return [[CurrentLocalDescription]].
        self.current_local_description.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-pendinglocaldesc>
    fn GetPendingLocalDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The pendingLocalDescription attribute MUST return [[PendingLocalDescription]].
        self.pending_local_description.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-setremotedescription>
    fn SetRemoteDescription(
        &self,
        current_realm: &mut CurrentRealm,
        desc: &RTCSessionDescriptionInit,
    ) -> RootedPromise {
        // XXXManishearth validate the current state
        let p = Promise::new_in_realm(current_realm);
        let this = Trusted::new(self);
        let desc: SessionDescription = desc.convert();
        let trusted_promise = TrustedPromise::from(&p);
        let task_source = self
            .global()
            .task_manager()
            .networking_task_source()
            .to_sendable();
        self.controller
            .borrow()
            .as_ref()
            .unwrap()
            .set_remote_description(
                desc.clone(),
                Box::new(move || {
                    task_source.queue(task!(remote_description_set: move |current_realm| {
                        // XXXManishearth spec actually asks for an intricate
                        // dance between pending/current local/remote descriptions
                        let this = this.root();
                        let desc = desc.convert();
                        let desc = RTCSessionDescription::new(
                            current_realm,
                            this.global().as_window(),
                            None,
                            desc.type_,
                            desc.sdp,
                        );
                        this.current_remote_description.set(Some(&desc));
                        trusted_promise.root(current_realm).resolve_native(current_realm, &())
                    }));
                }),
            );

        // FIXME: Remove this promise rejection when implementing the backend part of this method.
        p.reject_error(
            current_realm,
            Error::NotSupported(Some("Not supported this method".into())),
        );

        p
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-remotedescription>
    fn GetRemoteDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The remoteDescription attribute MUST return the remote description.
        //
        // The remote description is [[PendingRemoteDescription]] if it is not null, otherwise it is
        // [[CurrentRemoteDescription]].
        self.pending_remote_description
            .get()
            .or_else(|| self.current_remote_description.get())
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-currentremotedesc>
    fn GetCurrentRemoteDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The currentRemoteDescription attribute MUST return [[CurrentRemoteDescription]].
        self.current_remote_description.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-pendingremotedesc>
    fn GetPendingRemoteDescription(&self) -> Option<DomRoot<RTCSessionDescription>> {
        // The pendingRemoteDescription attribute MUST return [[PendingRemoteDescription]].
        self.pending_remote_description.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#legacy-interface-extensions>
    fn AddStream(&self, stream: &MediaStream) {
        for track in &*stream.get_tracks() {
            self.controller
                .borrow()
                .as_ref()
                .unwrap()
                .add_stream(&track.id());
        }
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcpeerconnection-icegatheringstate>
    fn IceGatheringState(&self) -> RTCIceGatheringState {
        self.ice_gathering_state.get()
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcpeerconnection-iceconnectionstate>
    fn IceConnectionState(&self) -> RTCIceConnectionState {
        self.ice_connection_state.get()
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcpeerconnection-signalingstate>
    fn SignalingState(&self) -> RTCSignalingState {
        self.signaling_state.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-peerconnection-connection-state>
    fn ConnectionState(&self) -> RTCPeerConnectionState {
        self.connection_state.get()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-getconfiguration>
    fn GetConfiguration(&self) -> RTCConfiguration {
        // When this method is called, the user agent MUST return the RTCConfiguration object stored
        // in the [[Configuration]] internal slot.
        self.configuration
            .borrow()
            .as_ref()
            .expect("Constructor guarantees the [[Configuration]] slot has a RTCConfiguration")
            .clone()
    }

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-setconfiguration>
    fn SetConfiguration(
        &self,
        cx: &mut JSContext,
        configuration: &RTCConfiguration,
    ) -> ErrorResult {
        // Step 1. Let connection be the RTCPeerConnection on which the method was invoked.

        // Step 2. If connection.[[IsClosed]] is true, throw an InvalidStateError.
        if self.is_closed.get() {
            return Err(Error::InvalidState(Some("Connection is closed".into())));
        }

        // Step 3. Set the configuration specified by configuration.
        self.set_configuration(cx, configuration.clone())?;

        Ok(())
    }

    /// <https://www.w3.org/TR/webrtc/#dom-rtcpeerconnection-close>
    fn Close(&self, cx: &mut JSContext) {
        // Step 1
        if self.is_closed.get() {
            return;
        }
        // Step 2
        self.is_closed.set(true);

        // Step 4
        self.signaling_state.set(RTCSignalingState::Closed);

        // Step 5 handled by backend
        self.controller
            .safe_borrow_mut(cx.no_gc())
            .as_ref()
            .unwrap()
            .quit();

        // Step 6
        for val in self.data_channels.borrow().values() {
            val.on_state_change(cx, DataChannelState::Closed);
        }

        // Step 7-10
        // (no current support for transports, etc)

        // Step 11
        self.ice_connection_state.set(RTCIceConnectionState::Closed);

        // Step 11
        // (no current support for connection state)
    }

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-onnegotiationneeded>
    event_handler!(
        negotiationneeded,
        GetOnnegotiationneeded,
        SetOnnegotiationneeded
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-onicecandidate>
    event_handler!(icecandidate, GetOnicecandidate, SetOnicecandidate);

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-onicecandidateerror>
    event_handler!(
        icecandidateerror,
        GetOnicecandidateerror,
        SetOnicecandidateerror
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-signalingstatechange>
    event_handler!(
        signalingstatechange,
        GetOnsignalingstatechange,
        SetOnsignalingstatechange
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-iceconnectionstatechange>
    event_handler!(
        iceconnectionstatechange,
        GetOniceconnectionstatechange,
        SetOniceconnectionstatechange
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-icegatheringstatechange>
    event_handler!(
        icegatheringstatechange,
        GetOnicegatheringstatechange,
        SetOnicegatheringstatechange
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-onconnectionstatechange>
    event_handler!(
        connectionstatechange,
        GetOnconnectionstatechange,
        SetOnconnectionstatechange
    );

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-ontrack>
    event_handler!(track, GetOntrack, SetOntrack);

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-generatecertificate>
    #[cfg(feature = "subtlecrypto")]
    fn GenerateCertificate(
        cx: &mut JSContext,
        window: &Window,
        keygen_algorithm: AlgorithmIdentifier,
    ) -> RootedPromise {
        let global = window.as_global_scope();

        // Step 1. Let keygenAlgorithm be the first argument to generateCertificate.

        // Step 2. Let expires be a value of 2592000000 (30*24*60*60*1000)
        let mut expires = 2_592_000_000;

        // Step 3. If keygenAlgorithm is an object, run the following steps:
        if let AlgorithmIdentifier::Object(object) = &keygen_algorithm {
            // Step 3.1. Let certificateExpiration be the result of converting the ECMAScript object
            // represented by keygenAlgorithm to an RTCCertificateExpiration dictionary.
            // Step 3.2. If the conversion fails with an error, return a promise that is rejected
            // with error.
            rooted!(&in(cx) let mut value = UndefinedValue());
            object.to_jsval(cx, value.handle_mut());
            let certificate_expiration = match RTCCertificateExpiration::new(cx, value.handle()) {
                Ok(ConversionResult::Success(value)) => value,
                Ok(ConversionResult::Failure(error)) => {
                    let promise = Promise::new(cx, global);
                    promise.reject_error(cx, Error::Type(error.into_owned()));
                    return promise;
                },
                Err(()) => {
                    let promise = Promise::new(cx, global);
                    promise.reject_error(cx, Error::JSFailed);
                    return promise;
                },
            };

            // Step 3.3. If certificateExpiration.expires is not undefined, set expires to
            // certificateExpiration.expires.
            if let Some(certificate_expiration_expires) = certificate_expiration.expires {
                expires = certificate_expiration_expires;
            }

            // Step 3.4. If expires is greater than 31536000000, set expires to 31536000000.
            if expires > 31_536_000_000 {
                expires = 31_536_000_000;
            }
        }

        // TODO:
        // Step 4. Let normalizedKeygenAlgorithm be the result of normalizing an algorithm with an
        // operation name of generateKey and a supportedAlgorithms value specific to production of
        // certificates for RTCPeerConnection.
        // Step 5. If the above normalization step fails with an error, return a promise that is
        // rejected with error.
        // Step 6. If the normalizedKeygenAlgorithm parameter identifies an algorithm that the user
        // agent cannot or will not use to generate a certificate for RTCPeerConnection, return a
        // promise that is rejected with a DOMException of type NotSupportedError. In particular,
        // normalizedKeygenAlgorithm MUST be an asymmetric algorithm that can be used to produce a
        // signature used to authenticate DTLS connections.

        // Step 7. Let p be a new promise.
        let promise = Promise::new(cx, global);

        // Step 8. Run the following steps in parallel:
        let trusted_window = Trusted::new(window);
        let trusted_promise = TrustedPromise::from(&promise);
        window
            .as_global_scope()
            .task_manager()
            .networking_task_source()
            .queue(task!(generate_certificate: move |cx| {
                let window = trusted_window.root();
                let global = window.as_global_scope();
                let promise = trusted_promise.root(cx);

                // TODO:
                // Step 8.1. Perform the generate key operation specified by
                // normalizedKeygenAlgorithm using keygenAlgorithm.
                // Step 8.2. Let generatedKeyingMaterial and generatedKeyCertificate be the private
                // keying material and certificate generated by the above step.

                // Step 8.3. Let certificate be a new RTCCertificate object.
                // Step 8.4. Set certificate.[[Expires]] to the current time plus expires value.
                // Step 8.5. Set certificate.[[Origin]] to the relevant settings object's origin.
                // Step 8.6. Store the generatedKeyingMaterial in a secure module, and let handle be
                // a reference identifier to it.
                let current_time = match SystemTime::now().duration_since(UNIX_EPOCH) {
                    Ok(current_time) => current_time.as_millis() as u64,
                    Err(_) => {
                        promise.reject_error(cx, Error::Operation(Some(
                            "System time is earlier than Unix Epoch".into()
                        )));
                        return;
                    }
                };
                let certificate = RTCCertificate::new(
                    cx,
                    &window,
                    current_time + expires,
                    window.origin().immutable().clone(),
                );

                // TODO:
                // Step 8.7. Set certificate.[[KeyingMaterialHandle]] to handle.
                // Step 8.8. Set certificate.[[Certificate]] to generatedCertificate.

                // Step 8.9. Queue a global task on the networking task source given the current
                // realm's global object as global to resolve p with certificate.
                let trusted_certificate = Trusted::new(&*certificate);
                let trusted_promise = TrustedPromise::from(&promise);
                global
                    .task_manager()
                    .networking_task_source()
                    .queue(task!(generate_certificate_resolve: move |cx| {
                        let certificate = trusted_certificate.root();
                        let promise = trusted_promise.root(cx);
                        promise.resolve_native(cx, &certificate);
                    }));
            }));

        // Step 9. Return p.
        promise
    }

    /// <https://www.w3.org/TR/webrtc/#dom-peerconnection-createdatachannel>
    fn CreateDataChannel(
        &self,
        cx: &mut JSContext,
        label: USVString,
        init: &RTCDataChannelInit,
    ) -> DomRoot<RTCDataChannel> {
        RTCDataChannel::new(cx, &self.global(), self, label, init, None)
    }

    // <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-ondatachannel>
    event_handler!(datachannel, GetOndatachannel, SetOndatachannel);

    /// <https://w3c.github.io/webrtc-pc/#dom-rtcpeerconnection-addtransceiver>
    fn AddTransceiver(
        &self,
        cx: &mut JSContext,
        _track_or_kind: MediaStreamTrackOrString,
        init: &RTCRtpTransceiverInit,
    ) -> DomRoot<RTCRtpTransceiver> {
        RTCRtpTransceiver::new(cx, &self.global(), init.direction)
    }
}

impl Convert<RTCSessionDescriptionInit> for SessionDescription {
    fn convert(self) -> RTCSessionDescriptionInit {
        let type_ = match self.type_ {
            SdpType::Answer => RTCSdpType::Answer,
            SdpType::Offer => RTCSdpType::Offer,
            SdpType::Pranswer => RTCSdpType::Pranswer,
            SdpType::Rollback => RTCSdpType::Rollback,
        };
        RTCSessionDescriptionInit {
            type_,
            sdp: self.sdp.into(),
        }
    }
}

impl Convert<SessionDescription> for &RTCSessionDescriptionInit {
    fn convert(self) -> SessionDescription {
        let type_ = match self.type_ {
            RTCSdpType::Answer => SdpType::Answer,
            RTCSdpType::Offer => SdpType::Offer,
            RTCSdpType::Pranswer => SdpType::Pranswer,
            RTCSdpType::Rollback => SdpType::Rollback,
        };
        SessionDescription {
            type_,
            sdp: self.sdp.to_string(),
        }
    }
}

impl Convert<RTCIceGatheringState> for GatheringState {
    fn convert(self) -> RTCIceGatheringState {
        match self {
            GatheringState::New => RTCIceGatheringState::New,
            GatheringState::Gathering => RTCIceGatheringState::Gathering,
            GatheringState::Complete => RTCIceGatheringState::Complete,
        }
    }
}

impl Convert<RTCIceConnectionState> for IceConnectionState {
    fn convert(self) -> RTCIceConnectionState {
        match self {
            IceConnectionState::New => RTCIceConnectionState::New,
            IceConnectionState::Checking => RTCIceConnectionState::Checking,
            IceConnectionState::Connected => RTCIceConnectionState::Connected,
            IceConnectionState::Completed => RTCIceConnectionState::Completed,
            IceConnectionState::Disconnected => RTCIceConnectionState::Disconnected,
            IceConnectionState::Failed => RTCIceConnectionState::Failed,
            IceConnectionState::Closed => RTCIceConnectionState::Closed,
        }
    }
}

impl Convert<RTCSignalingState> for SignalingState {
    fn convert(self) -> RTCSignalingState {
        match self {
            SignalingState::Stable => RTCSignalingState::Stable,
            SignalingState::HaveLocalOffer => RTCSignalingState::Have_local_offer,
            SignalingState::HaveRemoteOffer => RTCSignalingState::Have_remote_offer,
            SignalingState::HaveLocalPranswer => RTCSignalingState::Have_local_pranswer,
            SignalingState::HaveRemotePranswer => RTCSignalingState::Have_remote_pranswer,
            SignalingState::Closed => RTCSignalingState::Closed,
        }
    }
}

#[derive(Clone, JSTraceable, MallocSizeOf)]
enum Operation {
    /// <https://w3c.github.io/webrtc-pc/#dfn-creating-an-offer>
    CreateOffer,
    /// <https://w3c.github.io/webrtc-pc/#dfn-creating-an-answer>
    CreateAnswer,
}

#[derive(Clone, JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct ChainedOperation {
    connection: Dom<RTCPeerConnection>,
    operation: Operation,
    promise_handler: Dom<PromiseNativeHandler>,
}

impl ChainedOperation {
    fn root(&self) -> RootedOperation {
        RootedOperation {
            connection: DomRoot::from_ref(&self.connection),
            operation: self.operation.clone(),
            promise_handler: DomRoot::from_ref(&self.promise_handler),
        }
    }
}

struct RootedOperation {
    connection: DomRoot<RTCPeerConnection>,
    operation: Operation,
    promise_handler: DomRoot<PromiseNativeHandler>,
}

impl RootedOperation {
    fn execute(&self, cx: &mut CurrentRealm) -> RootedPromise {
        // NOTE: Remember to append `&self.promise_handler` to the returned promise. If the returned
        // promise is created in other functions called from here, remember to pass down the handler
        // so that those functions can append the handler to their returned promises.
        match &self.operation {
            // <https://w3c.github.io/webrtc-pc/#dfn-creating-an-offer>
            Operation::CreateOffer => self.connection.create_offer(cx, &self.promise_handler),
            // <https://w3c.github.io/webrtc-pc/#dfn-creating-an-answer>
            Operation::CreateAnswer => self.connection.create_answer(cx, &self.promise_handler),
        }
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct OperationPromiseFulfillmentHandler {
    connection: Dom<RTCPeerConnection>,
    promise: TracedPromise,
}

impl js::gc::Rootable for OperationPromiseFulfillmentHandler {}

impl Callback for OperationPromiseFulfillmentHandler {
    // Step 7.1 and 7.2 of <https://w3c.github.io/webrtc-pc/#chain-an-asynchronous-operation>
    fn callback(&self, cx: &mut CurrentRealm, v: HandleValue) {
        // Step 7.1. If connection.[[IsClosed]] is true, abort these steps.
        if self.connection.is_closed.get() {
            return;
        }

        // Step 7.2. If the promise returned by operation was fulfilled with a value, fulfill p with
        // that value.
        self.promise.resolve(cx, v)
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct OperationPromiseRejectionHandler {
    connection: Dom<RTCPeerConnection>,
    promise: TracedPromise,
}

impl js::gc::Rootable for OperationPromiseRejectionHandler {}

impl Callback for OperationPromiseRejectionHandler {
    // Step 7.1 and 7.3 of <https://w3c.github.io/webrtc-pc/#chain-an-asynchronous-operation>
    fn callback(&self, cx: &mut CurrentRealm, v: HandleValue) {
        // Step 7.1. If connection.[[IsClosed]] is true, abort these steps.
        if self.connection.is_closed.get() {
            return;
        }

        // Step 7.3. If the promise returned by operation was rejected with a value, reject p with
        // that value.
        self.promise.reject(cx, v)
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct ChainedPromiseHandler {
    connection: Dom<RTCPeerConnection>,
}

impl js::gc::Rootable for ChainedPromiseHandler {}

impl Callback for ChainedPromiseHandler {
    // Step 7.4 of <https://w3c.github.io/webrtc-pc/#chain-an-asynchronous-operation>
    fn callback(&self, cx: &mut CurrentRealm, _v: HandleValue) {
        // Step 7.4.1. If connection.[[IsClosed]] is true, abort these steps.
        if self.connection.is_closed.get() {
            return;
        }

        // Step 7.4.2. Remove the first element of [[Operations]].
        self.connection
            .operations
            .safe_borrow_mut(cx.no_gc())
            .pop_front();

        // Step 7.4.3. If [[Operations]] is non-empty, execute the operation represented by the
        // first element of [[Operations]], and abort these steps.
        if let Some(operation) = self
            .connection
            .operations
            .borrow()
            .front()
            .map(|operation| operation.root())
        {
            operation.execute(cx);
            return;
        }

        // Step 7.4.4. If connection.[[UpdateNegotiationNeededFlagOnEmptyChain]] is false, abort
        // these steps.
        if !self
            .connection
            .update_negotiation_needed_flag_on_empty_chain
            .get()
        {
            return;
        }

        // Step 7.4.5. Set connection.[[UpdateNegotiationNeededFlagOnEmptyChain]] to false.
        self.connection
            .update_negotiation_needed_flag_on_empty_chain
            .set(false);

        // TODO:
        // Step 7.4.6. Update the negotiation-needed flag for connection.
    }
}

/// <https://w3c.github.io/webrtc-pc/#dfn-validate-an-ice-server-url>
fn validate_ice_server_url(
    url: &str,
    username: Option<&str>,
    credential: Option<&str>,
) -> ErrorResult {
    // Step 1. Let parsedURL be the result of parsing url.
    // Step 2. If any of the following conditions apply, then throw a "SyntaxError" DOMException:
    //     * parsedURL is failure
    //     * parsedURL's scheme is neither "stun", "stuns", "turn", nor "turns"
    //     * parsedURL does not have an opaque path
    //     * parsedURL's opaque path contains one or more "/" or "@"
    //     * parsedURL's fragment is non-null
    //     * parsedURL's scheme is "stun" or "stuns", and parsedURL's query is non-null
    let parsed_url = ServoUrl::parse(url)
        .map_err(|_| Error::Syntax(Some("Failed to parse ICE server URL".into())))?;
    if !matches!(parsed_url.scheme(), "stun" | "stuns" | "turn" | "turns") {
        return Err(Error::Syntax(Some(
            r#"ICE server URL's scheme is neither "stun", "stuns", "turn", nor "turns""#.into(),
        )));
    }
    if !parsed_url.cannot_be_a_base() {
        return Err(Error::Syntax(Some(
            "ICE server URL's scheme does not have an opaque path".into(),
        )));
    }
    if parsed_url.path().contains(['/', '@']) {
        return Err(Error::Syntax(Some(
            r#"ICE server URL's opaque path contains one or more "/" or "@""#.into(),
        )));
    }
    if parsed_url.fragment().is_some() {
        return Err(Error::Syntax(Some(
            "ICE server URL's fragment is non-null".into(),
        )));
    }
    if matches!(parsed_url.scheme(), "stun" | "stuns") && parsed_url.query().is_some() {
        return Err(Error::Syntax(Some(
            r#"ICE server URL's scheme is "stun" or "stuns", and query is non-null"#.into(),
        )));
    }

    // Step 3. If parsedURL's scheme is not implemented by the user agent, then throw a
    // NotSupportedError.
    //
    // NOTE: Support all of "stun", "stuns", "tunr" and "turns".

    // Step 4. Let hostAndPortURL be result of parsing the concatenation of "https://" and
    // parsedURL's path.
    // Step 5. If hostAndPortURL is failure, then throw a "SyntaxError" DOMException.
    let host_and_port_url = ServoUrl::parse(&format!("https://{}", parsed_url.path()))
        .map_err(|_| Error::Syntax(Some("Failed to parse the hostAndPortURL".into())))?;

    // If hostAndPortURL's path, username, or password is non-null, then throw a "SyntaxError"
    // DOMException.
    //
    // NOTE: For HTTPS URLs, ServoUrl::path returns "/" when the path is empty or "/", which are
    // considered as null paths. So, we should
    // use
    //     host_and_port_url.path() != "/"
    // instead of
    //     host_and_port_url.path() != ""
    // to detect non-null paths.
    //
    // However, for HTTPS URLs, ServoUrl::path also returns "/" when the path is "\\" (a single
    // backslash), which is consider as a non-null path. So, we should add an extra condition
    //     parsed_url.path().contains('\\'))
    // to rule out this case.
    //
    // See: https://searchfox.org/firefox-main/rev/cd555a874a30a49ae70d549ccda5f7b3766184b0/dom/media/webrtc/common/IceServerParser.cpp#133-150
    if host_and_port_url.path() != "/" ||
        parsed_url.path().contains('\\') ||
        !host_and_port_url.username().is_empty() ||
        host_and_port_url.password().is_some()
    {
        return Err(Error::Syntax(Some(
            "The hostAndPortURL's path, username, or password is non-null".into(),
        )));
    }

    // Step 6. If parsedURL's query is non-null and if parsedURL's query is different from either
    // "transport=udp" or "transport=tcp", throw a "SyntaxError" DOMException.
    if parsed_url
        .query()
        .is_some_and(|query| !matches!(query, "transport=udp" | "transport=tcp"))
    {
        return Err(Error::Syntax(Some(
            concat!(
                "ICE server URL's query is non-null and different from either ",
                r#""transport=udp" or "transport=tcp\""#
            )
            .into(),
        )));
    }

    // Step 7. If parsedURL's' scheme is "turn" or "turns", and either of server.username or
    // server.credential are missing or their UTF-8 representations fail to conform to [RFC8489]
    // section 14.3 and [RFC8265] section 4.1 respectively, then throw an InvalidAccessError.
    //
    // NOTE: precis_profiles::OpaqueString assumes the input is a password and thus reject an empty
    // string. We should add an extra condition `username.is_empty()` to allow an empty string for
    // username.
    if matches!(parsed_url.scheme(), "turn" | "turns") &&
        (username.is_none_or(|username| {
            username.len() > 509 ||
                !(OpaqueString::enforce(username).is_ok() || username.is_empty())
        }) || credential.is_none_or(|credential| !OpaqueString::enforce(credential).is_ok()))
    {
        return Err(Error::InvalidAccess(Some(
            "Invalid UTF-8 representations of ICE server username or credential".into(),
        )));
    }

    Ok(())
}
