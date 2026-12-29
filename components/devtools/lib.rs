/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! An actor-based remote devtools server implementation. Only tested with
//! nightly Firefox versions at time of writing. Largely based on
//! reverse-engineering of Firefox chrome devtool logs and reading of
//! [code](https://searchfox.org/mozilla-central/source/devtools/server).

#![crate_name = "devtools"]
#![crate_type = "rlib"]
#![deny(unsafe_code)]

use std::borrow::ToOwned;
use std::collections::HashMap;
use std::io::Read;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::{Receiver, Sender, unbounded};
use devtools_traits::{
    ChromeToDevtoolsControlMsg, ConsoleLogLevel, ConsoleMessage, ConsoleMessageFields,
    DebuggerValue, DevtoolScriptControlMsg, DevtoolsControlMsg, DevtoolsPageInfo, DomMutation,
    EnvironmentInfo, FrameInfo, FrameOffset, NavigationState, NetworkEvent, PauseReason,
    ScriptToDevtoolsControlMsg, SourceInfo, WorkerId, get_time_stamp,
};
use embedder_traits::{AllowOrDeny, EmbedderMsg, EmbedderProxy};
use log::{trace, warn};
use malloc_size_of::{
    MallocConditionalShallowSizeOf, MallocConditionalSizeOf, MallocSizeOf, MallocSizeOfOps,
};
use malloc_size_of_derive::MallocSizeOf;
use profile_traits::path;
use rand::{Rng, rng};
use resource::{ResourceArrayType, ResourceAvailable};
use rustc_hash::FxHashMap;
use serde::Serialize;
use serde_json::{Map, Number, Value};
use servo_base::generic_channel::{self, GenericSender};
use servo_base::id::{BrowsingContextId, PipelineId, WebViewId};
use servo_config::pref;
use servo_url::ServoUrl;
use uuid::Uuid;

use crate::actor::{Actor, ActorEncode, ActorRegistry, ActorScope, MemoryCategory, new_actor_name};
use crate::actors::browsing_context::BrowsingContextActor;
use crate::actors::console::{CachedConsoleResource, ConsoleActor, Root};
use crate::actors::environment::EnvironmentActor;
use crate::actors::frame::FrameActor;
use crate::actors::framerate::FramerateActor;
use crate::actors::inspector::InspectorActor;
use crate::actors::inspector::walker::WalkerActor;
use crate::actors::network_event::NetworkEventActor;
use crate::actors::object::{ObjectActor, ObjectPropertyDescriptor};
use crate::actors::pause::PauseActor;
use crate::actors::root::RootActor;
use crate::actors::source::SourceActor;
use crate::actors::thread::{ThreadActor, ThreadInterruptedReply};
use crate::actors::watcher::WatcherActor;
use crate::actors::worker::{WorkerTargetActor, WorkerType};
use crate::id::IdMap;
use crate::network_handler::handle_network_event;
use crate::protocol::{DevtoolsConnection, JsonPacketStream};

mod actor;
/// <https://searchfox.org/mozilla-central/source/devtools/server/actors>
mod actors {
    pub mod blackboxing;
    pub mod breakpoint;
    pub mod browsing_context;
    pub mod console;
    pub mod device;
    pub mod environment;
    pub mod frame;
    pub mod framerate;
    pub mod inspector;
    pub mod long_string;
    pub mod memory;
    pub mod network_event;
    pub mod object;
    pub mod pause;
    pub mod performance;
    pub mod preference;
    pub mod process;
    pub mod property_iterator;
    pub mod reflow;
    pub mod root;
    pub mod source;
    pub mod stylesheets;
    pub mod symbol_iterator;
    pub mod tab;
    pub mod thread;
    pub mod timeline;
    pub mod watcher;
    pub mod worker;
}
mod id;
mod network_handler;
mod protocol;
mod resource;
use profile_traits::mem::{
    ProcessReports, ProfilerChan, Report, ReportKind, perform_memory_report,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq, MallocSizeOf)]
enum UniqueId {
    Pipeline(PipelineId),
    Worker(WorkerId),
}

#[derive(Serialize)]
pub(crate) struct EmptyReplyMsg {
    pub from: String,
}

#[derive(Serialize)]
pub(crate) struct ActorMsg {
    pub actor: String,
}

/// Spin up a devtools server that listens for connections on the specified port.
pub fn start_server(
    embedder: EmbedderProxy,
    mem_profiler_chan: ProfilerChan,
) -> Sender<DevtoolsControlMsg> {
    let (sender, receiver) = unbounded();
    {
        let sender = sender.clone();
        let sender2 = sender.clone();
        thread::Builder::new()
            .name("Devtools".to_owned())
            .spawn(move || {
                mem_profiler_chan.run_with_memory_reporting(
                    || {
                        if let Some(instance) = DevtoolsInstance::create(sender, receiver, embedder)
                        {
                            instance.run()
                        }
                    },
                    String::from("devtools-reporter"),
                    sender2,
                    |chan| {
                        DevtoolsControlMsg::FromChrome(
                            ChromeToDevtoolsControlMsg::CollectMemoryReport(chan),
                        )
                    },
                )
            })
            .expect("Thread spawning failed");
    }
    sender
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, MallocSizeOf)]
pub(crate) struct StreamId(u32);

struct DevtoolsInstance {
    registry: Arc<ActorRegistry>,
    id_map: Arc<Mutex<IdMap>>,
    browsing_contexts: FxHashMap<BrowsingContextId, String>,
    /// This is handed to clients so they can notify the devtools instance when
    /// their connection closes.
    sender: Sender<DevtoolsControlMsg>,
    receiver: Receiver<DevtoolsControlMsg>,
    pipelines: FxHashMap<PipelineId, BrowsingContextId>,
    pipeline_urls: FxHashMap<PipelineId, ServoUrl>,
    worker_urls: FxHashMap<WorkerId, ServoUrl>,
    actor_workers: FxHashMap<WorkerId, String>,
    actor_requests: HashMap<Uuid, String>,
    /// A map of active TCP connections to devtools clients.
    ///
    /// Client threads remove their connection from here once they exit.
    connections: Arc<Mutex<FxHashMap<StreamId, DevtoolsConnection>>>,
    next_resource_id: u64,
}

impl DevtoolsInstance {
    fn create(
        sender: Sender<DevtoolsControlMsg>,
        receiver: Receiver<DevtoolsControlMsg>,
        embedder: EmbedderProxy,
    ) -> Option<Self> {
        let address = if pref!(devtools_server_listen_address).is_empty() {
            SocketAddr::new(Ipv4Addr::new(127, 0, 0, 1).into(), 7000)
        } else if let Ok(addr) = SocketAddr::from_str(&pref!(devtools_server_listen_address)) {
            addr
        } else if let Ok(port) = pref!(devtools_server_listen_address).parse() {
            SocketAddr::new(Ipv4Addr::new(127, 0, 0, 1).into(), port)
        } else {
            SocketAddr::new(Ipv4Addr::new(127, 0, 0, 1).into(), 7000)
        };
        println!("Binding devtools to {address}");

        let bound = TcpListener::bind(address).ok().and_then(|l| {
            l.local_addr()
                .map(|addr| addr.port())
                .ok()
                .map(|port| (l, port))
        });

        // A token shared with the embedder to bypass permission prompt.
        let port = if bound.is_some() {
            Ok(address.port())
        } else {
            Err(())
        };
        let token = format!("{:X}", rng().next_u32());
        embedder.send(EmbedderMsg::OnDevtoolsStarted(port, token.clone()));

        let listener = match bound {
            Some((l, _)) => l,
            None => {
                return None;
            },
        };

        // Create basic actors
        let mut registry = ActorRegistry::default();
        RootActor::register(&mut registry);

        let instance = Self {
            registry: Arc::new(registry),
            id_map: Arc::new(Mutex::new(IdMap::default())),
            browsing_contexts: FxHashMap::default(),
            pipelines: FxHashMap::default(),
            pipeline_urls: FxHashMap::default(),
            worker_urls: FxHashMap::default(),
            sender: sender.clone(),
            receiver,
            actor_requests: HashMap::new(),
            actor_workers: FxHashMap::default(),
            connections: Default::default(),
            next_resource_id: 1,
        };

        thread::Builder::new()
            .name("DevtoolsCliAcceptor".to_owned())
            .spawn(move || {
                // accept connections and process them, spawning a new thread for each one
                for stream in listener.incoming() {
                    let mut stream = stream.expect("Can't retrieve stream");
                    if !allow_devtools_client(&mut stream, &embedder, &token) {
                        continue;
                    };
                    // connection succeeded and accepted
                    sender
                        .send(DevtoolsControlMsg::FromChrome(
                            ChromeToDevtoolsControlMsg::AddClient(stream),
                        ))
                        .unwrap();
                }
            })
            .expect("Thread spawning failed");

        Some(instance)
    }

    fn run(mut self) {
        let mut next_id = StreamId(0);
        while let Ok(msg) = self.receiver.recv() {
            trace!("{:?}", msg);
            match msg {
                DevtoolsControlMsg::FromChrome(ChromeToDevtoolsControlMsg::AddClient(stream)) => {
                    let id = next_id;
                    next_id = StreamId(id.0 + 1);

                    {
                        let connections = self.connections.lock().unwrap();
                        if connections.is_empty() {
                            // We used to have no connection, now we have one.
                            // Therefore, we need updates from script threads.
                            for browsing_context_name in self.browsing_contexts.values() {
                                let browsing_context_actor = self
                                    .registry
                                    .find::<BrowsingContextActor>(browsing_context_name);
                                browsing_context_actor.instruct_script_to_send_live_updates(true);
                            }
                        }
                    }

                    let connection: DevtoolsConnection = stream.into();
                    let registry = self.registry.clone();
                    let connections = self.connections.clone();
                    let sender_clone = self.sender.clone();
                    thread::Builder::new()
                        .name("DevtoolsClientHandler".to_owned())
                        .spawn(move || {
                            handle_client(registry, connection, id, connections, sender_clone)
                        })
                        .expect("Thread spawning failed");
                },
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::FramerateTick(
                    actor_name,
                    tick,
                )) => self.handle_framerate_tick(actor_name, tick),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::TitleChanged(
                    pipeline,
                    title,
                )) => self.handle_title_changed(pipeline, title),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::NewGlobal(
                    ids,
                    script_sender,
                    pageinfo,
                )) => self.handle_new_global(ids, script_sender, pageinfo),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::Navigate(
                    browsing_context,
                    state,
                )) => self.handle_navigate(browsing_context, state),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::ConsoleAPI(
                    pipeline_id,
                    console_message,
                    worker_id,
                )) => {
                    self.handle_console_resource(
                        pipeline_id,
                        worker_id,
                        CachedConsoleResource::ConsoleMessage(console_message),
                    );
                },
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::ClearConsole(
                    pipeline_id,
                    worker_id,
                )) => self.handle_clear_console(pipeline_id, worker_id),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::CreateSourceActor(
                    script_sender,
                    pipeline_id,
                    source_info,
                )) => self.handle_create_source_actor(script_sender, pipeline_id, source_info),
                DevtoolsControlMsg::FromScript(
                    ScriptToDevtoolsControlMsg::UpdateSourceContent(pipeline_id, source_content),
                ) => self.handle_update_source_content(pipeline_id, source_content),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::ReportPageError(
                    pipeline_id,
                    page_error,
                )) => self.handle_console_resource(
                    pipeline_id,
                    None,
                    CachedConsoleResource::PageError(page_error.into()),
                ),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::ReportCSSError(
                    pipeline_id,
                    css_error,
                )) => {
                    let console_message = ConsoleMessage {
                        fields: ConsoleMessageFields {
                            level: ConsoleLogLevel::Warn,
                            filename: css_error.filename,
                            line_number: css_error.line,
                            column_number: css_error.column,
                            time_stamp: get_time_stamp(),
                        },
                        arguments: vec![DebuggerValue::StringValue(css_error.msg)],
                        stacktrace: None,
                    };

                    self.handle_console_resource(
                        pipeline_id,
                        None,
                        CachedConsoleResource::ConsoleMessage(console_message),
                    )
                },
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::DomMutation(
                    pipeline_id,
                    dom_mutation,
                )) => {
                    self.handle_dom_mutation(pipeline_id, dom_mutation);
                },
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::DebuggerPause(
                    pipeline_id,
                    frame_offset,
                    pause_reason,
                )) => self.handle_debugger_pause(pipeline_id, frame_offset, pause_reason),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::CreateFrameActor(
                    result_sender,
                    pipeline_id,
                    frame_info,
                )) => self.handle_create_frame_actor(result_sender, pipeline_id, frame_info),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::CreateObjectActor(
                    result_sender,
                    pipeline_id,
                    worker_id,
                    value,
                )) => self.handle_create_object_actor(result_sender, pipeline_id, worker_id, value),
                DevtoolsControlMsg::FromScript(
                    ScriptToDevtoolsControlMsg::CreateEnvironmentActor(
                        result_sender,
                        pipeline_id,
                        worker_id,
                        environment,
                        parent,
                        actor,
                    ),
                ) => self.handle_create_environment_actor(
                    result_sender,
                    pipeline_id,
                    worker_id,
                    environment,
                    parent,
                    actor,
                ),
                DevtoolsControlMsg::FromScript(ScriptToDevtoolsControlMsg::WorkerExited(
                    worker_id,
                )) => self.handle_worker_exited(worker_id),
                DevtoolsControlMsg::FromChrome(ChromeToDevtoolsControlMsg::NetworkEvent(
                    request_id,
                    network_event,
                )) => {
                    // copy the connections vector
                    // FIXME: Why do we need to do this? Cloning the connections here is
                    // almost certainly wrong and means that they might shut down without
                    // us noticing.
                    let connections: Vec<DevtoolsConnection> =
                        self.connections.lock().unwrap().values().cloned().collect();
                    if !connections.is_empty() {
                        self.handle_network_event(connections, request_id, network_event);
                    }
                },
                DevtoolsControlMsg::FromChrome(ChromeToDevtoolsControlMsg::ServerExitMsg) => break,
                DevtoolsControlMsg::FromChrome(
                    ChromeToDevtoolsControlMsg::CollectMemoryReport(chan),
                ) => {
                    perform_memory_report(|ops| {
                        let reports = self.collect_memory_reports(ops);
                        chan.send(ProcessReports::new(reports));
                    });
                },
                DevtoolsControlMsg::FromChrome(ChromeToDevtoolsControlMsg::PipelineExited(
                    pipeline_id,
                )) => self.handle_pipeline_exited(pipeline_id),
                DevtoolsControlMsg::FromChrome(
                    ChromeToDevtoolsControlMsg::BrowsingContextClosed(browsing_context_id),
                ) => self.handle_browsing_context_closed(browsing_context_id),
                DevtoolsControlMsg::ClientExited => {
                    if self.connections.lock().unwrap().is_empty() {
                        self.actor_requests.clear();
                        self.registry.purge_client_session_actors();
                    }
                },
            }
        }

        // Shut down all active connections
        let mut connections = self.connections.lock().unwrap();
        for connection in connections.values_mut() {
            let _ = connection.shutdown(Shutdown::Both);
        }
        connections.clear();
    }

    fn handle_framerate_tick(&self, actor_name: String, tick: f64) {
        let framerate_actor = self.registry.find::<FramerateActor>(&actor_name);
        framerate_actor.add_tick(tick);
    }

    fn handle_navigate(&mut self, browsing_context_id: BrowsingContextId, state: NavigationState) {
        let Some(browsing_context_name) = self.browsing_contexts.get(&browsing_context_id) else {
            return;
        };
        let browsing_context_actor = self
            .registry
            .find::<BrowsingContextActor>(browsing_context_name);
        let watcher_actor = self
            .registry
            .find::<WatcherActor>(&browsing_context_actor.watcher_name);
        let mut id_map = self.id_map.lock().unwrap();
        let mut connections = self.connections.lock().unwrap();

        match &state {
            NavigationState::Start(url) => {
                watcher_actor.emit_will_navigate(
                    browsing_context_id,
                    url.clone(),
                    &mut connections.values_mut(),
                    &mut id_map,
                );
            },
            NavigationState::Stop(pipeline_id, page_info) => {
                self.pipeline_urls
                    .insert(*pipeline_id, page_info.url.clone());
                watcher_actor.emit_target_available_or_destroyed(
                    &browsing_context_actor,
                    &self.registry,
                    connections.values_mut(),
                    false,
                );

                let outer_window_id = id_map.outer_window_id(*pipeline_id);
                browsing_context_actor.update_pipeline(
                    *pipeline_id,
                    outer_window_id,
                    page_info.clone(),
                );

                watcher_actor.emit_target_available_or_destroyed(
                    &browsing_context_actor,
                    &self.registry,
                    connections.values_mut(),
                    true,
                );

                // TODO: Correctly destroy targets, we probably need to create new browsing context actors too.
            },
        }
    }

    // We need separate actor representations for each script global that exists;
    // clients can theoretically connect to multiple globals simultaneously.
    // TODO: move this into the root or target modules?
    fn handle_new_global(
        &mut self,
        ids: (BrowsingContextId, PipelineId, Option<WorkerId>, WebViewId),
        script_sender: GenericSender<DevtoolScriptControlMsg>,
        page_info: DevtoolsPageInfo,
    ) {
        let (browsing_context_id, pipeline_id, worker_id, webview_id) = ids;
        let id_map = &mut self.id_map.lock().unwrap();
        let devtools_browser_id = id_map.browser_id(webview_id);
        let devtools_browsing_context_id = id_map.browsing_context_id(browsing_context_id);
        let devtools_outer_window_id = id_map.outer_window_id(pipeline_id);

        if let Some(id) = worker_id {
            let console_name = new_actor_name::<ConsoleActor>();
            self.worker_urls.insert(id, page_info.url.clone());
            let scope = ActorScope::Worker(id);
            let thread_actor =
                ThreadActor::register(&self.registry, scope, script_sender.clone(), None);

            let worker_type = if page_info.is_service_worker {
                WorkerType::Service
            } else {
                WorkerType::Dedicated
            };
            let worker_actor = WorkerTargetActor::register(
                &self.registry,
                console_name.clone(),
                thread_actor.name().into(),
                id,
                page_info.url,
                worker_type,
                script_sender,
            );
            let root_actor = self.registry.find::<RootActor>("root");
            if page_info.is_service_worker {
                root_actor
                    .service_workers
                    .borrow_mut()
                    .push(worker_actor.name().into());
            } else {
                root_actor
                    .workers
                    .borrow_mut()
                    .push(worker_actor.name().into());
            }

            self.actor_workers.insert(id, worker_actor.name().into());

            ConsoleActor::register(
                &self.registry,
                scope,
                console_name,
                Root::DedicatedWorker(worker_actor.name().into()),
            );
        } else {
            self.pipeline_urls
                .insert(pipeline_id, page_info.url.clone());
            self.pipelines.insert(pipeline_id, browsing_context_id);
            let bc_scope = ActorScope::BrowsingContext(browsing_context_id);
            let browsing_context_name = self
                .browsing_contexts
                .entry(browsing_context_id)
                .or_insert_with(|| {
                    let console_name = new_actor_name::<ConsoleActor>();
                    let bc_actor = BrowsingContextActor::register(
                        &self.registry,
                        bc_scope,
                        console_name.clone(),
                        devtools_browser_id,
                        devtools_browsing_context_id,
                        page_info,
                        pipeline_id,
                        devtools_outer_window_id,
                        script_sender.clone(),
                    );
                    let bc_name: String = bc_actor.name().into();
                    ConsoleActor::register(
                        &self.registry,
                        bc_scope,
                        console_name,
                        Root::BrowsingContext(bc_name.clone()),
                    );
                    bc_name
                });
            let browsing_context_actor = self
                .registry
                .find::<BrowsingContextActor>(browsing_context_name);
            browsing_context_actor.handle_new_global(pipeline_id, script_sender);
            if !self.connections.lock().unwrap().is_empty() {
                browsing_context_actor.instruct_pipeline_to_send_live_updates(pipeline_id, true);
            }
        }
    }

    fn handle_pipeline_exited(&mut self, pipeline_id: PipelineId) {
        let browsing_context_id = self.pipelines.remove(&pipeline_id);
        self.pipeline_urls.remove(&pipeline_id);

        let target_scope = ActorScope::Pipeline(pipeline_id);
        self.actor_requests.retain(|_, actor_name| {
            self.registry
                .try_find::<NetworkEventActor>(actor_name)
                .is_some_and(|actor| actor.scope() != target_scope)
        });

        let removed_sources = self.registry.remove_actors_for_pipeline(pipeline_id);

        if let Some(browsing_context_id) = browsing_context_id &&
            let Some(browsing_context_name) = self.browsing_contexts.get(&browsing_context_id) &&
            let Some(browsing_context_actor) = self
                .registry
                .try_find::<BrowsingContextActor>(browsing_context_name)
        {
            browsing_context_actor.remove_pipeline(pipeline_id);
            self.registry
                .find::<ConsoleActor>(&browsing_context_actor.console_name)
                .remove_cached_events(&UniqueId::Pipeline(pipeline_id));
            let thread_actor = self
                .registry
                .find::<ThreadActor>(&browsing_context_actor.thread_name);
            thread_actor.source_manager.remove_sources(&removed_sources);
            thread_actor
                .frames
                .borrow_mut()
                .retain(|name| self.registry.contains(name));
        }
    }

    fn handle_browsing_context_closed(&mut self, browsing_context_id: BrowsingContextId) {
        let pipelines: Vec<PipelineId> = self
            .pipelines
            .iter()
            .filter_map(|(&pipeline_id, &bc_id)| {
                (bc_id == browsing_context_id).then_some(pipeline_id)
            })
            .collect();
        for pipeline_id in pipelines {
            self.handle_pipeline_exited(pipeline_id);
        }

        self.browsing_contexts.remove(&browsing_context_id);
        self.registry
            .find::<RootActor>("root")
            .remove_tabs_for_browsing_context(&self.registry, browsing_context_id);
        self.registry
            .remove_actors_for_browsing_context(browsing_context_id);
    }

    fn handle_worker_exited(&mut self, worker_id: WorkerId) {
        self.worker_urls.remove(&worker_id);
        if let Some(worker_name) = self.actor_workers.remove(&worker_id) {
            self.registry
                .find::<RootActor>("root")
                .remove_worker(&worker_name);
        }
        self.registry.remove_actors_for_worker(worker_id);
    }

    fn handle_title_changed(&self, pipeline_id: PipelineId, title: String) {
        let browsing_context_id = match self.pipelines.get(&pipeline_id) {
            Some(bc) => bc,
            None => return,
        };
        let browsing_context_name = match self.browsing_contexts.get(browsing_context_id) {
            Some(name) => name,
            None => return,
        };
        let browsing_context_actor = self
            .registry
            .find::<BrowsingContextActor>(browsing_context_name);
        browsing_context_actor.title_changed(pipeline_id, title);
    }

    fn handle_console_resource(
        &mut self,
        pipeline_id: PipelineId,
        worker_id: Option<WorkerId>,
        resource: CachedConsoleResource,
    ) {
        let console_actor_name = match self.find_console_actor(pipeline_id, worker_id) {
            Some(name) => name,
            None => return,
        };
        let console_actor = self.registry.find::<ConsoleActor>(&console_actor_name);
        let id = worker_id.map_or(UniqueId::Pipeline(pipeline_id), UniqueId::Worker);

        let mut connections = self.connections.lock().unwrap();
        console_actor.handle_console_resource(
            resource,
            id,
            &self.registry,
            connections.values_mut(),
        );
    }

    fn handle_dom_mutation(&mut self, pipeline_id: PipelineId, dom_mutation: DomMutation) {
        let Some(browsing_context_id) = self.pipelines.get(&pipeline_id) else {
            log::warn!("Devtools received notification for unknown pipeline {pipeline_id}");
            return;
        };
        let Some(browsing_context_name) = self.browsing_contexts.get(browsing_context_id) else {
            return;
        };
        let browsing_context_actor = self
            .registry
            .find::<BrowsingContextActor>(browsing_context_name);
        let inspector_actor = self
            .registry
            .find::<InspectorActor>(&browsing_context_actor.inspector_name);
        let walker_actor = self
            .registry
            .find::<WalkerActor>(&inspector_actor.walker_name);

        for connection in self.connections.lock().unwrap().values_mut() {
            let _ = walker_actor.handle_dom_mutation(dom_mutation.clone(), connection);
        }
    }

    fn handle_clear_console(&mut self, pipeline_id: PipelineId, worker_id: Option<WorkerId>) {
        let console_actor_name = match self.find_console_actor(pipeline_id, worker_id) {
            Some(name) => name,
            None => return,
        };
        let console_actor = self.registry.find::<ConsoleActor>(&console_actor_name);
        let id = worker_id.map_or(UniqueId::Pipeline(pipeline_id), UniqueId::Worker);

        for stream in self.connections.lock().unwrap().values_mut() {
            console_actor.send_clear_message(id.clone(), &self.registry, stream);
        }
    }

    fn find_console_actor(
        &self,
        pipeline_id: PipelineId,
        worker_id: Option<WorkerId>,
    ) -> Option<String> {
        if let Some(worker_id) = worker_id {
            let worker_name = self.actor_workers.get(&worker_id)?;
            Some(
                self.registry
                    .find::<WorkerTargetActor>(worker_name)
                    .console_name
                    .clone(),
            )
        } else {
            let browsing_context_id = self.pipelines.get(&pipeline_id)?;
            let browsing_context_name = self.browsing_contexts.get(browsing_context_id)?;
            Some(
                self.registry
                    .find::<BrowsingContextActor>(browsing_context_name)
                    .console_name
                    .clone(),
            )
        }
    }

    fn handle_network_event(
        &mut self,
        connections: Vec<DevtoolsConnection>,
        request_id: Uuid,
        network_event: NetworkEvent,
    ) {
        let (browsing_context_id, event_pipeline_id) = match &network_event {
            NetworkEvent::HttpRequest(req) => (req.browsing_context_id, Some(req.pipeline_id)),
            NetworkEvent::HttpRequestUpdate(req) => {
                (req.browsing_context_id, Some(req.pipeline_id))
            },
            NetworkEvent::HttpResponse(resp) => (resp.browsing_context_id, Some(resp.pipeline_id)),
            NetworkEvent::SecurityInfo(update) => (update.browsing_context_id, None),
        };

        let Some(browsing_context_name) = self.browsing_contexts.get(&browsing_context_id).cloned()
        else {
            return;
        };

        let pipeline_id = event_pipeline_id.unwrap_or_else(|| {
            self.registry
                .find::<BrowsingContextActor>(&browsing_context_name)
                .pipeline_id()
        });
        let scope = ActorScope::Pipeline(pipeline_id);

        let network_event_name = match self.actor_requests.get(&request_id) {
            Some(name) => name.clone(),
            None => self.create_network_event_actor(scope, request_id, browsing_context_name),
        };

        handle_network_event(
            Arc::clone(&self.registry),
            network_event_name,
            connections,
            network_event,
        )
    }

    /// Create a new NetworkEventActor for a given request ID and browsing context name.
    fn create_network_event_actor(
        &mut self,
        scope: ActorScope,
        request_id: Uuid,
        browsing_context_name: String,
    ) -> String {
        let resource_id = self.next_resource_id;
        self.next_resource_id += 1;

        let network_event_actor =
            NetworkEventActor::register(&self.registry, scope, resource_id, browsing_context_name);

        self.actor_requests
            .insert(request_id, network_event_actor.name().into());

        network_event_actor.name().into()
    }

    fn handle_create_source_actor(
        &mut self,
        script_sender: GenericSender<DevtoolScriptControlMsg>,
        pipeline_id: PipelineId,
        source_info: SourceInfo,
    ) {
        let scope = source_info
            .worker_id
            .map_or(ActorScope::Pipeline(pipeline_id), ActorScope::Worker);
        let source_content = source_info
            .content
            .or_else(|| self.registry.inline_source_content(pipeline_id));
        let source_actor = SourceActor::register(
            &self.registry,
            scope,
            pipeline_id,
            source_info.url,
            source_content,
            source_info.content_type,
            source_info.spidermonkey_id,
            source_info.introduction_type,
            script_sender,
        );
        let source_form = self
            .registry
            .find::<SourceActor>(source_actor.name())
            .source_form();

        if let Some(worker_id) = source_info.worker_id {
            let Some(worker_name) = self.actor_workers.get(&worker_id) else {
                return;
            };

            let thread_actor_name = self
                .registry
                .find::<WorkerTargetActor>(worker_name)
                .thread_name
                .clone();
            let thread_actor = self.registry.find::<ThreadActor>(&thread_actor_name);

            thread_actor.source_manager.add_source(source_actor.name());

            let worker_actor = self.registry.find::<WorkerTargetActor>(worker_name);

            for stream in self.connections.lock().unwrap().values_mut() {
                worker_actor.resource_array(
                    &source_form,
                    "source".into(),
                    ResourceArrayType::Available,
                    stream,
                );
            }
        } else {
            let Some(browsing_context_id) = self.pipelines.get(&pipeline_id) else {
                return;
            };
            let Some(browsing_context_name) = self.browsing_contexts.get(browsing_context_id)
            else {
                return;
            };

            // Notify browsing context about the new source
            let browsing_context_actor = self
                .registry
                .find::<BrowsingContextActor>(browsing_context_name);

            let thread_actor = self
                .registry
                .find::<ThreadActor>(&browsing_context_actor.thread_name);
            thread_actor.source_manager.add_source(source_actor.name());

            for stream in self.connections.lock().unwrap().values_mut() {
                browsing_context_actor.resource_array(
                    &source_form,
                    "source".into(),
                    ResourceArrayType::Available,
                    stream,
                );
            }
        }
    }

    fn handle_update_source_content(&mut self, pipeline_id: PipelineId, source_content: String) {
        for source_name in self.registry.source_actor_names_for_pipeline(pipeline_id) {
            let source_actor = self.registry.find::<SourceActor>(&source_name);
            let mut content = source_actor.content.borrow_mut();
            if content.is_none() {
                *content = Some(source_content.clone());
            }
        }

        // Store the source content separately for any future source actors that get created *after* we finish parsing
        // the HTML. For example, adding an `import` to an inline module script can delay it until after parsing.
        self.registry
            .set_inline_source_content(pipeline_id, source_content);
    }

    fn handle_debugger_pause(
        &mut self,
        pipeline_id: PipelineId,
        frame_offset: FrameOffset,
        pause_reason: PauseReason,
    ) {
        let Some(browsing_context_name) = self
            .pipelines
            .get(&pipeline_id)
            .and_then(|id| self.browsing_contexts.get(id))
        else {
            return;
        };

        let browsing_context_actor = self
            .registry
            .find::<BrowsingContextActor>(browsing_context_name);
        let thread_actor = self
            .registry
            .find::<ThreadActor>(&browsing_context_actor.thread_name);

        let pause_name = PauseActor::register(&self.registry, ActorScope::Pipeline(pipeline_id))
            .name()
            .into();
        let frame_actor = self.registry.find::<FrameActor>(&frame_offset.actor);
        frame_actor.set_offset(frame_offset.column, frame_offset.line);
        let frame = frame_actor.encode(&self.registry);

        let msg = ThreadInterruptedReply {
            from: thread_actor.name().into(),
            type_: "paused".to_owned(),
            actor: pause_name,
            frame,
            why: pause_reason,
        };

        for stream in self.connections.lock().unwrap().values_mut() {
            let _ = stream.write_json_packet(&msg);
        }
    }

    fn handle_create_frame_actor(
        &mut self,
        result_sender: GenericSender<String>,
        pipeline_id: PipelineId,
        frame: FrameInfo,
    ) {
        let Some(browsing_context_id) = self.pipelines.get(&pipeline_id) else {
            return;
        };
        let Some(browsing_context_name) = self.browsing_contexts.get(browsing_context_id) else {
            return;
        };
        let browsing_context_actor = self
            .registry
            .find::<BrowsingContextActor>(browsing_context_name);
        let thread_actor = self
            .registry
            .find::<ThreadActor>(&browsing_context_actor.thread_name);

        let source_name = match thread_actor
            .source_manager
            .find_source(&self.registry, &frame.url)
        {
            Some(source_actor) => source_actor.name().into(),
            None => {
                warn!("No source actor found for URL: {}", frame.url);
                return;
            },
        };

        let frame_actor = FrameActor::register(
            &self.registry,
            ActorScope::Pipeline(pipeline_id),
            source_name,
            frame,
        );

        let _ = result_sender.send(frame_actor.name().into());
    }

    fn collect_memory_reports(&self, ops: &mut MallocSizeOfOps) -> Vec<Report> {
        let mut buckets: FxHashMap<(ActorScope, MemoryCategory), usize> = FxHashMap::default();
        let registry_bytes = self.registry.conditional_shallow_size_of(ops) +
            self.registry
                .collect_memory_reports(ops, &mut |scope, category, size| {
                    if size > 0 {
                        *buckets.entry((scope, category)).or_default() += size;
                    }
                }) +
            self.id_map.conditional_size_of(ops) +
            self.browsing_contexts.size_of(ops) +
            self.sender.size_of(ops) +
            self.receiver.size_of(ops) +
            self.pipelines.size_of(ops) +
            self.pipeline_urls.size_of(ops) +
            self.worker_urls.size_of(ops) +
            self.actor_workers.size_of(ops) +
            self.actor_requests.size_of(ops) +
            self.connections.conditional_size_of(ops) +
            self.next_resource_id.size_of(ops);

        let mut server_bytes = 0;
        let mut reports = vec![Report {
            path: path!["devtools", "registry"],
            kind: ReportKind::ExplicitJemallocHeapSize,
            size: registry_bytes,
        }];

        let mut id_map = self.id_map.lock().unwrap();
        for ((scope, category), size) in buckets {
            if size == 0 {
                continue;
            }
            let scope_segment = match scope {
                ActorScope::Server => {
                    server_bytes += size;
                    continue;
                },
                ActorScope::BrowsingContext(browsing_context_id) => {
                    let id = id_map.browsing_context_id(browsing_context_id).value();
                    format!("browsing-context({id})")
                },
                ActorScope::Pipeline(pipeline_id) => {
                    let url = self
                        .pipeline_urls
                        .get(&pipeline_id)
                        .map_or_else(|| "unknown".to_owned(), ToString::to_string);
                    format!("global({url}, pipeline={pipeline_id})")
                },
                ActorScope::Worker(worker_id) => {
                    let url = self
                        .worker_urls
                        .get(&worker_id)
                        .map_or_else(|| "unknown".to_owned(), ToString::to_string);
                    format!("global({url}, worker={worker_id})")
                },
            };
            reports.push(Report {
                path: path!["devtools", scope_segment, category.as_str()],
                kind: ReportKind::ExplicitJemallocHeapSize,
                size,
            });
        }
        drop(id_map);

        reports.push(Report {
            path: path!["devtools", "server"],
            kind: ReportKind::ExplicitJemallocHeapSize,
            size: server_bytes,
        });
        reports.sort_by(|a, b| a.path.cmp(&b.path));
        reports
    }

    fn handle_create_object_actor(
        &mut self,
        result_sender: GenericSender<String>,
        pipeline_id: PipelineId,
        worker_id: Option<WorkerId>,
        value: DebuggerValue,
    ) {
        let DebuggerValue::ObjectValue {
            actor,
            class,
            own_property_length,
            preview,
            prototype,
        } = value
        else {
            return;
        };

        let scope = worker_id.map_or(ActorScope::Pipeline(pipeline_id), ActorScope::Worker);
        let object_actor = ObjectActor::register(
            &self.registry,
            scope,
            actor,
            class,
            own_property_length,
            preview.map(|preview| *preview),
            prototype.map(|prototype| *prototype),
        );
        let _ = result_sender.send(object_actor);
    }

    fn handle_create_environment_actor(
        &mut self,
        result_sender: GenericSender<String>,
        pipeline_id: PipelineId,
        worker_id: Option<WorkerId>,
        environment_info: EnvironmentInfo,
        parent: Option<String>,
        actor: Option<String>,
    ) {
        let scope = worker_id.map_or(ActorScope::Pipeline(pipeline_id), ActorScope::Worker);
        let environment_name = EnvironmentActor::register_or_update(
            &self.registry,
            scope,
            environment_info,
            parent,
            actor,
        );
        let _ = result_sender.send(environment_name);
    }
}

fn allow_devtools_client(stream: &mut TcpStream, embedder: &EmbedderProxy, token: &str) -> bool {
    // By-pass prompt if we receive a valid token.
    let token = format!("25:{{\"auth_token\":\"{}\"}}", token);
    let mut buf = [0; 28];
    let timeout = std::time::Duration::from_millis(500);
    // This will read but not consume the bytes from the stream.
    stream.set_read_timeout(Some(timeout)).unwrap();
    let peek = stream.peek(&mut buf);
    stream.set_read_timeout(None).unwrap();
    if let Ok(len) = peek &&
        len == buf.len() &&
        let Ok(s) = std::str::from_utf8(&buf) &&
        s == token
    {
        // Consume the message as it was relevant to us.
        let _ = stream.read_exact(&mut buf);
        return true;
    };

    // No token found. Prompt user
    let (request_sender, request_receiver) =
        generic_channel::channel().expect("Failed to create IPC channel!");
    embedder.send(EmbedderMsg::RequestDevtoolsConnection(request_sender));
    request_receiver.recv().unwrap() == AllowOrDeny::Allow
}

/// Process the input from a single devtools client until EOF.
fn handle_client(
    registry: Arc<ActorRegistry>,
    mut stream: DevtoolsConnection,
    stream_id: StreamId,
    connections: Arc<Mutex<FxHashMap<StreamId, DevtoolsConnection>>>,
    sender: Sender<DevtoolsControlMsg>,
) {
    let Ok(peer) = stream.peer_addr() else {
        let _ = sender.send(DevtoolsControlMsg::ClientExited);
        return;
    };
    log::info!("Connection established to {peer}");
    let msg = registry.encode::<RootActor, _>("root");
    if let Err(error) = stream.write_json_packet(&msg) {
        warn!("Failed to send initial packet from root actor: {error:?}");
        let _ = sender.send(DevtoolsControlMsg::ClientExited);
        return;
    }

    connections
        .lock()
        .unwrap()
        .insert(stream_id, stream.clone());

    loop {
        match stream.read_json_packet() {
            Ok(Some(json_packet)) => {
                if let Err(()) = registry.handle_message(
                    json_packet.as_object().unwrap(),
                    &mut stream,
                    stream_id,
                ) {
                    log::error!("Devtools actor stopped responding");
                    let _ = stream.shutdown(Shutdown::Both);
                    break;
                }
            },
            Ok(None) => {
                log::info!("Devtools connection closed");
                break;
            },
            Err(err_msg) => {
                log::error!("Failed to read message from devtools client: {}", err_msg);
                break;
            },
        }
    }

    connections.lock().unwrap().remove(&stream_id);
    registry.cleanup(stream_id);
    let _ = sender.send(DevtoolsControlMsg::ClientExited);
}

/// <https://searchfox.org/mozilla-central/source/devtools/server/actors/object/utils.js#148>
pub(crate) fn debugger_value_to_json(
    registry: &ActorRegistry,
    scope: ActorScope,
    value: DebuggerValue,
) -> Value {
    let mut v = Map::new();
    match value {
        DebuggerValue::VoidValue => {
            v.insert("type".to_owned(), Value::String("undefined".to_owned()));
            Value::Object(v)
        },
        DebuggerValue::NullValue(uninitialized) => {
            v.insert("type".to_owned(), Value::String("null".to_owned()));
            if uninitialized {
                v.insert("uninitialized".to_owned(), Value::Bool(true));
            }
            Value::Object(v)
        },
        DebuggerValue::BooleanValue(boolean) => Value::Bool(boolean),
        DebuggerValue::NumberValue(val) => {
            if val.is_nan() {
                v.insert("type".to_owned(), Value::String("NaN".to_owned()));
                Value::Object(v)
            } else if val.is_infinite() {
                if val < 0. {
                    v.insert("type".to_owned(), Value::String("-Infinity".to_owned()));
                } else {
                    v.insert("type".to_owned(), Value::String("Infinity".to_owned()));
                }
                Value::Object(v)
            } else if val == 0. && val.is_sign_negative() {
                v.insert("type".to_owned(), Value::String("-0".to_owned()));
                Value::Object(v)
            } else {
                Value::Number(Number::from_f64(val).unwrap())
            }
        },
        DebuggerValue::StringValue(str) => Value::String(str),
        DebuggerValue::ObjectValue {
            actor,
            class,
            own_property_length,
            preview,
            prototype,
        } => {
            let object_name = ObjectActor::register(
                registry,
                scope,
                actor,
                class,
                own_property_length,
                preview.map(|preview| *preview),
                prototype.map(|prototype| *prototype),
            );
            let object_msg = registry.encode::<ObjectActor, _>(&object_name);
            let value = serde_json::to_value(object_msg).unwrap_or_default();
            Value::Object(value.as_object().cloned().unwrap_or_default())
        },
    }
}

/// Port of Firefox's `getConsoleTableMessageItems`.
fn console_table_items(
    registry: &ActorRegistry,
    scope: ActorScope,
    value: &DebuggerValue,
    load_sub_properties: bool,
) -> Option<Map<String, Value>> {
    let DebuggerValue::ObjectValue {
        preview: Some(preview),
        ..
    } = value
    else {
        return None;
    };

    let mut items = Map::new();
    if let Some(array_items) = &preview.items {
        // isArray(grip) -> ignoreNonIndexedProperties: only indices, no `length`.
        for (index, item) in array_items.iter().enumerate() {
            items.insert(
                index.to_string(),
                table_descriptor(registry, scope, item, load_sub_properties, true, true, true),
            );
        }
    } else if let Some(entries) = &preview.entries {
        // Map -> enumEntries()
        for (index, (key, value)) in entries.iter().enumerate() {
            let mut entry_preview = Map::new();
            entry_preview.insert(
                "key".to_owned(),
                debugger_value_to_json(registry, scope, key.clone()),
            );
            entry_preview.insert(
                "value".to_owned(),
                debugger_value_to_json(registry, scope, value.clone()),
            );

            let mut entry = Map::new();
            entry.insert("type".to_owned(), Value::String("mapEntry".to_owned()));
            entry.insert("preview".to_owned(), Value::Object(entry_preview));

            items.insert(
                index.to_string(),
                serde_json::to_value(ObjectPropertyDescriptor {
                    value: Value::Object(entry),
                    configurable: Some(false),
                    enumerable: true,
                    writable: Some(false),
                    is_accessor: None,
                })
                .unwrap(),
            );
        }
    } else if let Some(properties) = &preview.own_properties {
        for property in properties {
            items.insert(
                property.name.clone(),
                table_descriptor(
                    registry,
                    scope,
                    &property.value,
                    load_sub_properties,
                    property.configurable,
                    property.enumerable,
                    property.writable,
                ),
            );
        }
    }

    Some(items)
}

fn table_descriptor(
    registry: &ActorRegistry,
    scope: ActorScope,
    value: &DebuggerValue,
    load_sub_properties: bool,
    configurable: bool,
    enumerable: bool,
    writable: bool,
) -> Value {
    let mut grip = debugger_value_to_json(registry, scope, value.clone());

    // "We need to load sub-properties as well to render the table in a nice way."
    // Firefox only goes one level deep.
    if load_sub_properties &&
        let Some(sub_properties) = console_table_items(registry, scope, value, false) &&
        let Some(grip_object) = grip.as_object_mut()
    {
        grip_object.insert("ownProperties".to_owned(), Value::Object(sub_properties));
    }

    serde_json::to_value(ObjectPropertyDescriptor {
        value: grip,
        configurable: Some(configurable),
        enumerable,
        writable: Some(writable),
        is_accessor: None,
    })
    .unwrap()
}
