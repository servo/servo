/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use servo_media_streams::registry::MediaStreamId;
use servo_media_webrtc::datachannel::{DataChannelId, DataChannelInit, DataChannelMessage};
use servo_media_webrtc::thread::InternalEvent;
use servo_media_webrtc::{
    BundlePolicy, IceCandidate, SdpType, SessionDescription, WebRtcController,
    WebRtcControllerBackend, WebRtcDataChannelResult, WebRtcError, WebRtcResult, WebRtcSignaller,
};

pub struct GenericWebRtcController {
    /// Signaller used to trigger callback functions at script thread.
    #[expect(dead_code)]
    signaller: Box<dyn WebRtcSignaller>,
    /// Controller containing an event loop that listen events from script thread.
    #[expect(dead_code)]
    controller: WebRtcController,
}

impl WebRtcControllerBackend for GenericWebRtcController {
    fn configure(&mut self, _: &str, _: BundlePolicy) -> WebRtcResult {
        Ok(())
    }

    fn set_remote_description(
        &mut self,
        _: SessionDescription,
        _: Box<dyn FnOnce() + Send + 'static>,
    ) -> WebRtcResult {
        Ok(())
    }

    fn set_local_description(
        &mut self,
        _: SessionDescription,
        _: Box<dyn FnOnce() + Send + 'static>,
    ) -> WebRtcResult {
        Ok(())
    }

    fn add_ice_candidate(&mut self, _: IceCandidate) -> WebRtcResult {
        Ok(())
    }

    fn create_offer(
        &mut self,
        callback: Box<dyn FnOnce(SessionDescription) + Send + 'static>,
    ) -> WebRtcResult {
        // FIXME: Generate an SDP offer, instead of using a placeholder.
        let session_description = SessionDescription {
            type_: SdpType::Offer,
            sdp: String::new(),
        };

        callback(session_description);

        Ok(())
    }

    fn create_answer(
        &mut self,
        callback: Box<dyn FnOnce(SessionDescription) + Send + 'static>,
    ) -> WebRtcResult {
        // FIXME: Generate an SDP answer, instead of using a placeholder.
        let session_description = SessionDescription {
            type_: SdpType::Answer,
            sdp: String::new(),
        };

        callback(session_description);

        Ok(())
    }

    fn add_stream(&mut self, _: &MediaStreamId) -> WebRtcResult {
        Ok(())
    }

    fn create_data_channel(&mut self, _: &DataChannelInit) -> WebRtcDataChannelResult {
        Ok(0)
    }

    fn close_data_channel(&mut self, _: &DataChannelId) -> WebRtcResult {
        Ok(())
    }

    fn send_data_channel_message(
        &mut self,
        _: &DataChannelId,
        _: &DataChannelMessage,
    ) -> WebRtcResult {
        Ok(())
    }

    fn internal_event(&mut self, _: InternalEvent) -> WebRtcResult {
        Ok(())
    }

    fn quit(&mut self) {}
}

pub fn construct(
    signaller: Box<dyn WebRtcSignaller>,
    controller: WebRtcController,
) -> Result<GenericWebRtcController, WebRtcError> {
    Ok(GenericWebRtcController {
        signaller,
        controller,
    })
}
