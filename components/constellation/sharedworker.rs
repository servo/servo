/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;
use std::thread::JoinHandle;

use crossbeam_channel::Sender;
use layout_api::ScriptThreadFactory;
use net_traits::ResourceThreads;
use net_traits::image_cache::ImageCacheFactory;
use serde::{Deserialize, Serialize};
use servo_base::generic_channel::{self, GenericCallback, GenericSender, SendError};
use servo_base::id::ScriptEventLoopId;
#[cfg(feature = "multiprocess")]
use servo_config::opts::{self, Opts};
#[cfg(feature = "multiprocess")]
use servo_config::{prefs, prefs::Preferences};
use servo_constellation_traits::{
    ServiceWorkerManagerFactory, SharedWorkerManagerMessage, SharedWorkerManagerSenders,
};
use servo_url::ImmutableOrigin;

use crate::Constellation;
#[cfg(feature = "multiprocess")]
use crate::process_manager::Process;
#[cfg(feature = "multiprocess")]
use crate::sandboxing::{UnprivilegedContent, spawn_multiprocess};

pub(crate) enum SharedWorkerManagerHost {
    Thread(JoinHandle<()>),
    #[cfg(feature = "multiprocess")]
    Process(Process),
}

struct ManagerExit {
    id: ScriptEventLoopId,
    sender: Sender<ScriptEventLoopId>,
}

impl Drop for ManagerExit {
    fn drop(&mut self) {
        let _ = self.sender.send(self.id);
    }
}

/// <https://html.spec.whatwg.org/multipage/#shared-worker-manager>
#[derive(Deserialize, Serialize)]
pub struct SharedWorkerUnprivilegedContent {
    #[cfg(feature = "multiprocess")]
    pub opts: Opts,
    #[cfg(feature = "multiprocess")]
    pub prefs: Box<Preferences>,
    senders: SharedWorkerManagerSenders,
    origin: ImmutableOrigin,
}

impl SharedWorkerUnprivilegedContent {
    pub(crate) fn spawn<STF: ScriptThreadFactory, SWF: ServiceWorkerManagerFactory>(
        constellation: &Constellation<STF, SWF>,
        origin: ImmutableOrigin,
        resource_threads: ResourceThreads,
        id: ScriptEventLoopId,
        exit_sender: Sender<ScriptEventLoopId>,
    ) -> Result<
        (
            GenericSender<SharedWorkerManagerMessage>,
            SharedWorkerManagerHost,
        ),
        SendError,
    > {
        let (sender, receiver) = generic_channel::channel().ok_or(SendError::Disconnected)?;
        let exit = ManagerExit {
            id,
            sender: exit_sender,
        };
        let lifeline = GenericCallback::new(move |_| {
            let _keep_alive = &exit;
        })?;
        let content = Self {
            #[cfg(feature = "multiprocess")]
            opts: (*opts::get()).clone(),
            #[cfg(feature = "multiprocess")]
            prefs: Box::new(prefs::get().clone()),
            senders: SharedWorkerManagerSenders {
                resource_threads,
                paint_api: constellation.paint_proxy.cross_process_paint_api.clone(),
                system_font_service_sender: constellation.system_font_service.to_sender(),
                receiver,
                namespace_request_sender: constellation.namespace_ipc_sender.clone(),
                lifeline,
            },
            origin,
        };
        #[cfg(feature = "multiprocess")]
        if opts::get().multiprocess {
            let process = spawn_multiprocess(UnprivilegedContent::SharedWorker(content))?;
            return Ok((sender, SharedWorkerManagerHost::Process(process)));
        }
        let thread = content.start::<STF>(constellation.image_cache_factory.clone());
        Ok((sender, SharedWorkerManagerHost::Thread(thread)))
    }

    pub fn start<STF: ScriptThreadFactory>(
        self,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
    ) -> JoinHandle<()> {
        STF::create_shared_worker_manager(self.senders, self.origin, image_cache_factory)
    }
}
