/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The [Response](https://fetch.spec.whatwg.org/#responses) object
//! resulting from a [fetch operation](https://fetch.spec.whatwg.org/#concept-fetch)
use std::sync::atomic::AtomicBool;

use http::HeaderMap;
use hyper_serde::Serde;
use malloc_size_of_derive::MallocSizeOf;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use servo_arc::Arc;
use servo_base::generic_channel::{GenericCallback, GenericSender, GenericSharedMemory, SendError};
use servo_url::ServoUrl;
use tokio::sync::watch;

use crate::fetch::headers::extract_mime_type_as_mime;
use crate::http_status::HttpStatus;
use crate::resource_fetch_timing::{ResourceFetchTimingContainer, ResourceTimingType};
use crate::{
    FetchMetadata, FilteredMetadata, Metadata, NetworkError, ReferrerPolicy, ResourceFetchTiming,
    TlsSecurityInfo,
};

/// [Response type](https://fetch.spec.whatwg.org/#concept-response-type)
#[derive(Clone, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum ResponseType {
    Basic,
    Cors,
    Default,
    Error(NetworkError),
    Opaque,
    OpaqueRedirect,
}

/// [Response termination reason](https://fetch.spec.whatwg.org/#concept-response-termination-reason)
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum TerminationReason {
    EndUserAbort,
    Fatal,
    Timeout,
}

/// The response body can still be pushed to after fetch
/// This provides a way to store unfinished response bodies
#[derive(Clone, Debug, Default, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum ResponseBody {
    #[default]
    Empty, // XXXManishearth is this necessary, or is Done(vec![]) enough?
    #[serde(with = "serde_bytes")]
    Receiving(Vec<u8>),
    #[serde(with = "serde_bytes")]
    Done(Vec<u8>),
}

/// <https://fetch.spec.whatwg.org/#concept-filtered-response-opaque>
pub type OpaqueResponseBody =
    GenericCallback<GenericSender<Result<GenericSharedMemory, NetworkError>>>;

pub(crate) type OpaqueResponseBodySender =
    watch::Sender<Option<Result<Arc<Mutex<ResponseBody>>, NetworkError>>>;

/// <https://fetch.spec.whatwg.org/#concept-internal-response>
pub(crate) fn opaque_response_body()
-> Result<(OpaqueResponseBody, OpaqueResponseBodySender), SendError> {
    let (sender, receiver) = watch::channel(None::<Result<Arc<Mutex<ResponseBody>>, NetworkError>>);
    let runtime = tokio::runtime::Handle::current();
    let handle = OpaqueResponseBody::new(move |reply| {
        let Ok(reply) = reply else { return };
        let mut receiver = receiver.clone();
        runtime.spawn(async move {
            let result = match receiver.wait_for(Option::is_some).await {
                Ok(completed) => match completed.as_ref().expect("waited for completion") {
                    Ok(body) => match &*body.lock() {
                        ResponseBody::Done(bytes) => Ok(GenericSharedMemory::from_bytes(bytes)),
                        ResponseBody::Empty => Ok(GenericSharedMemory::from_vec(Vec::new())),
                        ResponseBody::Receiving(_) => Err(NetworkError::LoadCancelled),
                    },
                    Err(error) => Err(error.clone()),
                },
                Err(_) => Err(NetworkError::LoadCancelled),
            };
            let _ = reply.send(result);
        });
    })?;
    Ok((handle, sender))
}

impl ResponseBody {
    pub fn is_done(&self) -> bool {
        match *self {
            ResponseBody::Done(..) => true,
            ResponseBody::Empty | ResponseBody::Receiving(..) => false,
        }
    }
}

/// <https://fetch.spec.whatwg.org/#response-redirect-taint>
#[derive(Clone, Copy, Debug, Default, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum RedirectTaint {
    #[default]
    SameOrigin,
    SameSite,
    CrossSite,
}

/// [Cache state](https://fetch.spec.whatwg.org/#concept-response-cache-state)
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum CacheState {
    None,
    Local,
    Validated,
    Partial,
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct ResponseInit {
    pub url: ServoUrl,
    #[serde(
        deserialize_with = "::hyper_serde::deserialize",
        serialize_with = "::hyper_serde::serialize"
    )]
    pub headers: HeaderMap,
    pub status_code: u16,
    pub referrer: Option<ServoUrl>,
    pub location_url: Option<Result<ServoUrl, String>>,
}

/// A [Response](https://fetch.spec.whatwg.org/#concept-response) as defined by the Fetch spec
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct Response {
    pub response_type: ResponseType,
    pub termination_reason: Option<TerminationReason>,
    url: Option<ServoUrl>,
    pub url_list: Vec<ServoUrl>,
    pub status: HttpStatus,
    #[serde(
        deserialize_with = "::hyper_serde::deserialize",
        serialize_with = "::hyper_serde::serialize"
    )]
    pub headers: HeaderMap,
    #[conditional_malloc_size_of]
    pub body: Arc<Mutex<ResponseBody>>,
    pub cache_state: CacheState,
    pub tls_security_info: Option<TlsSecurityInfo>,
    pub referrer: Option<ServoUrl>,
    /// <https://fetch.spec.whatwg.org/#response-redirect-taint>
    pub redirect_taint: RedirectTaint,
    pub referrer_policy: ReferrerPolicy,
    /// [CORS-exposed header-name list](https://fetch.spec.whatwg.org/#concept-response-cors-exposed-header-name-list)
    pub cors_exposed_header_name_list: Vec<String>,
    /// [Location URL](https://fetch.spec.whatwg.org/#concept-response-location-url)
    pub location_url: Option<Result<ServoUrl, String>>,
    /// [Internal response](https://fetch.spec.whatwg.org/#concept-internal-response), only used if the Response
    /// is a filtered response
    pub internal_response: Option<Box<Response>>,
    /// whether or not to try to return the internal_response when asked for actual_response
    pub return_internal: bool,
    /// <https://fetch.spec.whatwg.org/#concept-response-aborted>
    #[conditional_malloc_size_of]
    pub aborted: Arc<AtomicBool>,
    /// track network metrics
    pub resource_timing: ResourceFetchTimingContainer,

    /// <https://fetch.spec.whatwg.org/#concept-response-range-requested-flag>
    pub range_requested: bool,

    /// <https://fetch.spec.whatwg.org/#response-request-includes-credentials>
    /// A response has an associated request-includes-credentials, which is initially true.
    pub request_includes_credentials: bool,
}

impl Response {
    /// <https://fetch.spec.whatwg.org/#concept-response-url>
    pub fn new(url: ServoUrl, resource_timing: ResourceFetchTiming) -> Response {
        Self::new_with_url(Some(url), resource_timing)
    }

    /// <https://fetch.spec.whatwg.org/#concept-response-url>
    pub fn new_with_url(url: Option<ServoUrl>, resource_timing: ResourceFetchTiming) -> Response {
        Response {
            response_type: ResponseType::Default,
            termination_reason: None,
            url,
            url_list: vec![],
            status: HttpStatus::default(),
            headers: HeaderMap::new(),
            body: Arc::new(Mutex::new(ResponseBody::Empty)),
            cache_state: CacheState::None,
            tls_security_info: None,
            referrer: None,
            referrer_policy: ReferrerPolicy::EmptyString,
            cors_exposed_header_name_list: vec![],
            location_url: None,
            internal_response: None,
            return_internal: true,
            aborted: Arc::new(AtomicBool::new(false)),
            resource_timing: resource_timing.into(),
            range_requested: false,
            request_includes_credentials: true,
            redirect_taint: Default::default(),
        }
    }

    pub fn from_init(init: ResponseInit, resource_timing_type: ResourceTimingType) -> Response {
        let mut res = Response::new(init.url, ResourceFetchTiming::new(resource_timing_type));
        res.location_url = init.location_url;
        res.headers = init.headers;
        res.referrer = init.referrer;
        res.status = HttpStatus::new_raw(init.status_code, vec![]);
        res
    }

    /// <https://fetch.spec.whatwg.org/#concept-response-clone>
    pub fn from_metadata(metadata: &Metadata) -> Self {
        // Step 2: Let newResponse be a copy of response, except for its body.
        let mut response = Self::new(
            metadata.final_url.clone(),
            metadata
                .timing
                .clone()
                .unwrap_or_else(|| ResourceFetchTiming::new(ResourceTimingType::None)),
        );
        response.status.clone_from(&metadata.status);
        if let Some(headers) = &metadata.headers {
            response.headers.clone_from(headers);
        }
        response.location_url.clone_from(&metadata.location_url);
        response.referrer.clone_from(&metadata.referrer);
        response.referrer_policy = metadata.referrer_policy;
        response
            .tls_security_info
            .clone_from(&metadata.tls_security_info);
        response.redirect_taint = metadata.redirect_taint;
        if let Some(cached) = &metadata.cache_response {
            response.url_list.clone_from(&cached.url_list);
            response
                .cors_exposed_header_name_list
                .clone_from(&cached.cors_exposed_header_name_list);
            response.range_requested = cached.range_requested;
            response.request_includes_credentials = cached.request_includes_credentials;
            response.cache_state = cached.cache_state;
        }
        response
    }

    pub fn network_error(e: NetworkError) -> Response {
        Response {
            response_type: ResponseType::Error(e),
            termination_reason: None,
            url: None,
            url_list: vec![],
            status: HttpStatus::new_error(),
            headers: HeaderMap::new(),
            body: Arc::new(Mutex::new(ResponseBody::Empty)),
            cache_state: CacheState::None,
            tls_security_info: None,
            referrer: None,
            referrer_policy: ReferrerPolicy::EmptyString,
            cors_exposed_header_name_list: vec![],
            location_url: None,
            internal_response: None,
            return_internal: true,
            aborted: Arc::new(AtomicBool::new(false)),
            resource_timing: ResourceFetchTiming::new(ResourceTimingType::Error).into(),
            range_requested: false,
            request_includes_credentials: true,
            redirect_taint: Default::default(),
        }
    }

    pub fn url(&self) -> Option<&ServoUrl> {
        self.url.as_ref()
    }

    pub fn is_network_error(&self) -> bool {
        matches!(self.response_type, ResponseType::Error(..))
    }

    pub fn get_network_error(&self) -> Option<&NetworkError> {
        match self.response_type {
            ResponseType::Error(ref e) => Some(e),
            _ => None,
        }
    }

    pub fn set_network_error(&mut self, network_error: NetworkError) {
        self.response_type = ResponseType::Error(network_error);
    }

    pub fn actual_response(&self) -> &Response {
        match &self.internal_response {
            Some(internal_response) if self.return_internal => internal_response,
            _ => self,
        }
    }

    #[expect(
        clippy::unnecessary_unwrap,
        reason = "match doesn't work, the borrow checker is overly conservative about &mut here"
    )]
    pub fn actual_response_mut(&mut self) -> &mut Response {
        if self.return_internal && self.internal_response.is_some() {
            self.internal_response.as_mut().unwrap()
        } else {
            self
        }
    }

    pub fn to_actual(self) -> Response {
        match self.internal_response {
            Some(internal_response) if self.return_internal => *internal_response,
            _ => self,
        }
    }

    pub fn get_resource_timing(&self) -> &ResourceFetchTimingContainer {
        &self.resource_timing
    }

    /// Convert to a filtered response, of type `filter_type`.
    /// Do not use with type Error or Default
    pub fn to_filtered(self, filter_type: ResponseType) -> Response {
        assert!(!matches!(
            filter_type,
            ResponseType::Default | ResponseType::Error(..)
        ));

        let mut old_response = self.to_actual();

        if let ResponseType::Error(e) = old_response.response_type {
            return Response::network_error(e);
        }

        // This is ok as we always set the `response.headers` in all branches in the following.
        let old_headers = std::mem::take(&mut old_response.headers);
        let mut response = old_response.clone();
        response.response_type = filter_type;

        match response.response_type {
            ResponseType::Default | ResponseType::Error(..) => unreachable!(),

            ResponseType::Basic => {
                let headers = old_headers
                    .iter()
                    .filter(|(name, _)| {
                        let name = name.as_str();
                        !name.eq_ignore_ascii_case("set-cookie") &&
                            !name.eq_ignore_ascii_case("set-cookie2")
                    })
                    .map(|(n, v)| (n.clone(), v.clone()))
                    .collect();
                response.headers = headers;
            },

            ResponseType::Cors => {
                let headers = old_headers
                    .iter()
                    .filter(|(name, _)| {
                        let name = name.as_str();
                        if name.eq_ignore_ascii_case("cache-control") ||
                            name.eq_ignore_ascii_case("content-language") ||
                            name.eq_ignore_ascii_case("content-length") ||
                            name.eq_ignore_ascii_case("content-type") ||
                            name.eq_ignore_ascii_case("expires") ||
                            name.eq_ignore_ascii_case("last-modified") ||
                            name.eq_ignore_ascii_case("pragma")
                        {
                            true
                        } else if name.eq_ignore_ascii_case("set-cookie") ||
                            name.eq_ignore_ascii_case("set-cookie2")
                        {
                            false
                        } else {
                            response
                                .cors_exposed_header_name_list
                                .iter()
                                .any(|h| h.as_str().eq_ignore_ascii_case(name))
                        }
                    })
                    .map(|(n, v)| (n.clone(), v.clone()))
                    .collect();
                response.headers = headers;
            },

            ResponseType::Opaque => {
                response.url_list = vec![];
                response.url = None;
                response.headers = HeaderMap::new();
                response.status = HttpStatus::new_error();
                response.body = Arc::new(Mutex::new(ResponseBody::Empty));
                response.cache_state = CacheState::None;
            },

            ResponseType::OpaqueRedirect => {
                response.headers = HeaderMap::new();
                response.status = HttpStatus::new_error();
                response.body = Arc::new(Mutex::new(ResponseBody::Empty));
                response.cache_state = CacheState::None;
            },
        }

        old_response.headers = old_headers;
        response.internal_response = Some(Box::new(old_response));

        response
    }

    /// <https://fetch.spec.whatwg.org/#concept-response-url>
    pub fn metadata(&self) -> Result<FetchMetadata, NetworkError> {
        // TODO: Clean this up by only constructing necessary fields.
        fn init_metadata(response: &Response, url: &ServoUrl) -> Metadata {
            let mut metadata = Metadata::default(url.clone());
            metadata.set_content_type(extract_mime_type_as_mime(&response.headers).as_ref());
            metadata.location_url.clone_from(&response.location_url);
            metadata.headers = Some(Serde(response.headers.clone()));
            metadata.status.clone_from(&response.status);
            metadata.referrer.clone_from(&response.referrer);
            metadata.referrer_policy = response.referrer_policy;
            metadata.redirected = response.actual_response().url_list.len() > 1;
            metadata
                .tls_security_info
                .clone_from(&response.tls_security_info);
            metadata.redirect_taint = response.redirect_taint;
            metadata
        }

        if let Some(error) = self.get_network_error() {
            return Err(error.clone());
        }

        let metadata = self.url.as_ref().map(|url| init_metadata(self, url));
        if let Some(ref response) = self.internal_response {
            match response.url {
                Some(ref url) => {
                    let unsafe_metadata = init_metadata(response, url);

                    match self.response_type {
                        ResponseType::Basic => Ok(FetchMetadata::Filtered {
                            filtered: FilteredMetadata::Basic(metadata.unwrap().into()),
                            unsafe_: unsafe_metadata,
                        }),
                        ResponseType::Cors => Ok(FetchMetadata::Filtered {
                            filtered: FilteredMetadata::Cors(metadata.unwrap().into()),
                            unsafe_: unsafe_metadata,
                        }),
                        ResponseType::Default => unreachable!(),
                        ResponseType::Error(ref network_err) => Err(network_err.clone()),
                        ResponseType::Opaque => Ok(FetchMetadata::Filtered {
                            filtered: FilteredMetadata::Opaque,
                            unsafe_: unsafe_metadata,
                        }),
                        ResponseType::OpaqueRedirect => Ok(FetchMetadata::Filtered {
                            filtered: FilteredMetadata::OpaqueRedirect(url.clone()),
                            unsafe_: unsafe_metadata,
                        }),
                    }
                },
                None => Err(NetworkError::ResourceLoadError(
                    "No url found in unsafe response".to_owned(),
                )),
            }
        } else {
            assert_eq!(self.response_type, ResponseType::Default);
            metadata.map(FetchMetadata::Unfiltered).ok_or_else(|| {
                NetworkError::ResourceLoadError(
                    "A response without a URL has no fetch metadata".to_owned(),
                )
            })
        }
    }
}
