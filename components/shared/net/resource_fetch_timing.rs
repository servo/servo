/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use malloc_size_of_derive::MallocSizeOf;
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use servo_arc::Arc;
use servo_base::cross_process_instant::CrossProcessInstant;

/// <https://fetch.spec.whatwg.org/#connection-timing-info>
#[derive(Clone, Debug, Default, Deserialize, MallocSizeOf, Serialize)]
pub struct ConnectionTimingInfo {
    /// <https://fetch.spec.whatwg.org/#connection-timing-info-domain-lookup-start-time>
    pub domain_lookup_start_time: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#connection-timing-info-connection-start-time>
    pub connection_start_time: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#connection-timing-info-connection-end-time>
    pub connection_end_time: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#connection-timing-info-secure-connection-start-time>
    pub secure_connection_start_time: Option<CrossProcessInstant>,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct ResourceFetchTiming {
    /// Whether the timing allow check passed.
    pub timing_check_passed: bool,
    pub timing_type: ResourceTimingType,
    /// Number of redirects until final resource (currently limited to 20)
    pub redirect_count: u16,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-start-time>
    pub request_start: Option<CrossProcessInstant>,
    pub response_start: Option<CrossProcessInstant>,
    pub fetch_start: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-end-time>
    pub response_end: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-redirect-start-time>
    pub redirect_start: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-redirect-end-time>
    pub redirect_end: Option<CrossProcessInstant>,
    pub start_time: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-final-service-worker-start-time>
    pub final_service_worker_start_time: Option<CrossProcessInstant>,
    /// <https://fetch.spec.whatwg.org/#fetch-timing-info-final-connection-timing-info>
    pub final_connection_timing_info: Option<ConnectionTimingInfo>,
    pub preloaded: bool,
}

#[derive(Clone)]
pub enum RedirectStartValue {
    Zero,
    FetchStart,
}

#[derive(Clone)]
pub enum RedirectEndValue {
    Zero,
    ResponseEnd,
}

// TODO: refactor existing code to use this enum for setting time attributes
// suggest using this with all time attributes in the future
#[derive(Clone)]
pub enum ResourceTimeValue {
    Zero,
    Now,
    FetchStart,
    RedirectStart,
}

#[derive(Clone)]
pub enum ResourceAttribute {
    RedirectCount(u16),
    DomainLookupStart,
    RequestStart,
    ResponseStart,
    RedirectStart(RedirectStartValue),
    RedirectEnd(RedirectEndValue),
    FetchStart,
    ConnectStart(CrossProcessInstant),
    ConnectEnd(CrossProcessInstant),
    SecureConnectionStart,
    ResponseEnd,
    StartTime(ResourceTimeValue),
    FinalServiceWorkerStartTime,
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum ResourceTimingType {
    Resource,
    Navigation,
    Error,
    None,
}

impl ResourceFetchTiming {
    pub fn new(timing_type: ResourceTimingType) -> ResourceFetchTiming {
        ResourceFetchTiming {
            timing_type,
            timing_check_passed: true,
            redirect_count: 0,
            request_start: None,
            response_start: None,
            fetch_start: None,
            redirect_start: None,
            redirect_end: None,
            response_end: None,
            start_time: None,
            final_service_worker_start_time: None,
            final_connection_timing_info: None,
            preloaded: false,
        }
    }

    // TODO currently this is being set with precise time ns when it should be time since
    // time origin (as described in Performance::now)
    pub fn set_attribute(&mut self, attribute: ResourceAttribute) {
        // TODO: Implement the navigation TAO check and compute redirectCount
        // according to HTML instead of hiding it here.
        if !self.timing_check_passed && matches!(attribute, ResourceAttribute::RedirectCount(_)) {
            return;
        }
        let now = Some(CrossProcessInstant::now());
        match attribute {
            ResourceAttribute::DomainLookupStart => {
                self.connection_timing_info_mut().domain_lookup_start_time = now
            },
            ResourceAttribute::RedirectCount(count) => self.redirect_count = count,
            ResourceAttribute::RequestStart => self.request_start = now,
            ResourceAttribute::ResponseStart => self.response_start = now,
            ResourceAttribute::RedirectStart(val) => match val {
                RedirectStartValue::Zero => self.redirect_start = None,
                RedirectStartValue::FetchStart => {
                    if self.redirect_start.is_none() {
                        self.redirect_start = self.fetch_start
                    }
                },
            },
            ResourceAttribute::RedirectEnd(val) => match val {
                RedirectEndValue::Zero => self.redirect_end = None,
                RedirectEndValue::ResponseEnd => self.redirect_end = self.response_end,
            },
            ResourceAttribute::FetchStart => self.fetch_start = now,
            ResourceAttribute::ConnectStart(instant) => {
                self.connection_timing_info_mut().connection_start_time = Some(instant)
            },
            ResourceAttribute::ConnectEnd(instant) => {
                self.connection_timing_info_mut().connection_end_time = Some(instant)
            },
            ResourceAttribute::SecureConnectionStart => {
                self.connection_timing_info_mut()
                    .secure_connection_start_time = now
            },
            ResourceAttribute::ResponseEnd => self.response_end = now,
            ResourceAttribute::StartTime(val) => match val {
                ResourceTimeValue::RedirectStart if self.redirect_start.is_none() => {},
                _ => self.start_time = self.get_time_value(val),
            },
            ResourceAttribute::FinalServiceWorkerStartTime => {
                self.final_service_worker_start_time = now
            },
        }
    }

    /// <https://fetch.spec.whatwg.org/#create-an-opaque-timing-info>
    pub fn create_opaque_timing_info(&self) -> ResourceFetchTiming {
        // To create an opaque timing info, given timingInfo (a fetch timing
        // info), return a new fetch timing info whose start time and
        // post-redirect start time are timingInfo's start time, end time is
        // timingInfo's end time, and render-blocking is timingInfo's
        // render-blocking.
        ResourceFetchTiming {
            timing_check_passed: self.timing_check_passed,
            timing_type: self.timing_type,
            redirect_count: 0,
            request_start: None,
            response_start: None,
            fetch_start: self.start_time,
            response_end: self.response_end,
            redirect_start: None,
            redirect_end: None,
            start_time: self.start_time,
            final_service_worker_start_time: None,
            final_connection_timing_info: None,
            preloaded: false,
        }
    }

    fn connection_timing_info_mut(&mut self) -> &mut ConnectionTimingInfo {
        self.final_connection_timing_info
            .get_or_insert_with(ConnectionTimingInfo::default)
    }

    fn get_time_value(&self, time: ResourceTimeValue) -> Option<CrossProcessInstant> {
        match time {
            ResourceTimeValue::Zero => None,
            ResourceTimeValue::Now => Some(CrossProcessInstant::now()),
            ResourceTimeValue::FetchStart => self.fetch_start,
            ResourceTimeValue::RedirectStart => self.redirect_start,
        }
    }

    pub fn mark_timing_check_failed(&mut self) {
        self.timing_check_passed = false;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, MallocSizeOf)]
/// A simple container of [`ResourceFetchTiming`] to allow easy sharing between threads and allow to set multiple attributes in sequence.
pub struct ResourceFetchTimingContainer(
    #[conditional_malloc_size_of] Arc<Mutex<ResourceFetchTiming>>,
);

impl ResourceFetchTimingContainer {
    pub fn set_attribute(&self, attribute: ResourceAttribute) {
        self.0.lock().set_attribute(attribute);
    }

    /// Set multiple attributes in sequence.
    pub fn set_attributes(&self, attributes: &[ResourceAttribute]) {
        let mut inner = self.0.lock();
        for attribute in attributes {
            inner.set_attribute(attribute.clone());
        }
    }

    pub fn inner(&self) -> MutexGuard<'_, ResourceFetchTiming> {
        self.0.lock()
    }
}

impl From<ResourceFetchTiming> for ResourceFetchTimingContainer {
    fn from(value: ResourceFetchTiming) -> Self {
        ResourceFetchTimingContainer(Arc::new(Mutex::new(value)))
    }
}
