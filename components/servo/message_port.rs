/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use embedder_traits::{EmbedderMsg, EmbedderProxy, JSValue};
use servo_base::generic_channel::GenericCallback;
use servo_base::id::{MessagePortId, MessagePortRouterId, WebViewId};
use servo_constellation_traits::{EmbedderToConstellationMessage, MessagePortMsg, PostMessageData};

use crate::proxies::ConstellationProxy;

pub struct MessagePort {
    port_id: MessagePortId,
    entangled: MessagePortId,
    constellation_proxy: ConstellationProxy,
}

impl MessagePort {
    pub(crate) fn new(
        port_id: MessagePortId,
        entangled: MessagePortId,
        constellation_proxy: ConstellationProxy,
        embedder_proxy: EmbedderProxy,
        webview_id: WebViewId,
    ) -> MessagePort {
        let port_control_callback = GenericCallback::new(move |message| match message {
            Ok(message) => match message {
                MessagePortMsg::CompleteTransfer(..) => {},
                MessagePortMsg::CompletePendingTransfer(..) => {},
                MessagePortMsg::CompleteDisentanglement(..) => unreachable!(),
                MessagePortMsg::NewTask(message_port_id, task) => {
                    let data = match task.data {
                        PostMessageData::StructuredClone(..) => unreachable!(),
                        PostMessageData::Serialized(data) => data,
                    };
                    let _ = embedder_proxy.send(EmbedderMsg::PostMessage(
                        webview_id,
                        message_port_id,
                        data,
                    ));
                },
            },
            Err(err) => log::warn!("Error receiving a MessagePortMsg: {:?}", err),
        })
        .expect("could not create callback");

        let router_id = MessagePortRouterId::new();
        constellation_proxy.send(EmbedderToConstellationMessage::NewMessagePortRouter(
            router_id,
            port_control_callback,
        ));
        constellation_proxy.send(EmbedderToConstellationMessage::CompleteMessagePortTransfer(
            router_id, port_id,
        ));

        MessagePort {
            port_id,
            entangled,
            constellation_proxy,
        }
    }

    pub(crate) fn id(&self) -> MessagePortId {
        self.port_id
    }

    pub fn post_message(&self, value: JSValue) {
        self.constellation_proxy
            .send(EmbedderToConstellationMessage::PostMessageToMessagePort(
                self.entangled,
                value,
            ));
    }
}
