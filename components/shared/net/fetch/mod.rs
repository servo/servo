/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use servo_url::origin::Scheme;
use servo_url::{Host, ImmutableOrigin};

use self::headers::get_value_from_header_list;
use crate::policy_container::EmbedderPolicyValue;
use crate::pub_domains::{pub_suffix, reg_suffix};
use crate::request::{Origin, RequestClient};
use crate::response::Response;

pub mod fetch_controller;
pub mod headers;

/// <https://fetch.spec.whatwg.org/#cross-origin-resource-policy-check>
#[derive(PartialEq)]
pub enum CrossOriginResourcePolicy {
    Allowed,
    Blocked,
}

pub enum ForNavigation {
    Yes,
    No,
}

/// <https://fetch.spec.whatwg.org/#cross-origin-resource-policy-check>
pub fn cross_origin_resource_policy_check(
    origin: &Origin,
    request_client: &RequestClient,
    response: &Response,
    for_navigation: ForNavigation,
) -> CrossOriginResourcePolicy {
    // Step 1. Set forNavigation to false if it is not given.

    // Step 2. Let embedderPolicy be settingsObject’s policy container’s embedder policy.
    let embedder_policy = &request_client.policy_container.embedder_policy;

    // Step 3. If the cross-origin resource policy internal check with origin, "unsafe-none",
    // response, and forNavigation returns blocked, then return blocked.
    if cross_origin_resource_policy_internal_check(
        origin,
        EmbedderPolicyValue::UnsafeNone,
        response,
        &for_navigation,
    ) == CrossOriginResourcePolicy::Blocked
    {
        return CrossOriginResourcePolicy::Blocked;
    }

    // TODO Step 4. If the cross-origin resource policy internal check with origin,
    // embedderPolicy’s report-only value, response, and forNavigation returns blocked, then queue
    // a cross-origin embedder policy CORP violation report with response, settingsObject,
    // destination, and true.

    // Step 5. If the cross-origin resource policy internal check with origin, embedderPolicy’s
    // value, response, and forNavigation returns allowed, then return allowed.
    if cross_origin_resource_policy_internal_check(
        origin,
        embedder_policy.value,
        response,
        &for_navigation,
    ) == CrossOriginResourcePolicy::Allowed
    {
        return CrossOriginResourcePolicy::Allowed;
    }

    // TODO Step 6. Queue a cross-origin embedder policy CORP violation report with response,
    // settingsObject, destination, and false.

    // Step 7. Return blocked.
    CrossOriginResourcePolicy::Blocked
}

/// <https://fetch.spec.whatwg.org/#cross-origin-resource-policy-internal-check>
fn cross_origin_resource_policy_internal_check(
    origin: &Origin,
    embedder_policy_value: EmbedderPolicyValue,
    response: &Response,
    for_navigation: &ForNavigation,
) -> CrossOriginResourcePolicy {
    // Step 1. If forNavigation is true and embedderPolicyValue is "unsafe-none", then return allowed.
    if let ForNavigation::Yes = for_navigation &&
        let EmbedderPolicyValue::UnsafeNone = embedder_policy_value
    {
        return CrossOriginResourcePolicy::Allowed;
    }

    // Step 2. Let policy be the result of getting `Cross-Origin-Resource-Policy` from response’s header list.
    let header = get_value_from_header_list("cross-origin-resource-policy", &response.headers);
    let policy = header
        .as_deref()
        .and_then(|value| str::from_utf8(value).ok());

    // Step 3. If policy is neither `same-origin`, `same-site`, nor `cross-origin`, then set policy to null.
    let policy = policy
        .filter(|&s| s == "same-origin" || s == "same-site" || s == "cross-origin")
        // Step 4. If policy is null, then switch on embedderPolicyValue:
        .or(match embedder_policy_value {
            // Do nothing.
            EmbedderPolicyValue::UnsafeNone => None,
            // Set policy to `same-origin`.
            EmbedderPolicyValue::RequireCorp => Some("same-origin"),
        });

    // Step 5. Switch on policy:
    match policy {
        Some("same-origin") => {
            // If origin is same origin with response’s URL’s origin, then return allowed.
            if let Origin::Origin(request_origin) = origin &&
                response
                    .url()
                    .is_some_and(|url| request_origin == &url.origin())
            {
                return CrossOriginResourcePolicy::Allowed;
            }

            // Otherwise, return blocked.
            CrossOriginResourcePolicy::Blocked
        },
        Some("same-site") => {
            if let Some(response_url) = response.url() {
                // If all of the following are true
                // origin is schemelessly same site with response’s URL’s origin
                // origin’s scheme is "https" or response’s URL’s scheme is not "https"
                // then return allowed.
                if let Origin::Origin(request_origin) = origin &&
                    is_schemelessly_same_site(request_origin, &response_url.origin()) &&
                    (request_origin.scheme() == Some(&Scheme::Https) ||
                        response_url.scheme() != "https")
                {
                    return CrossOriginResourcePolicy::Allowed;
                }
            }
            // Otherwise, return blocked.
            CrossOriginResourcePolicy::Blocked
        },
        // Return allowed.
        _ => CrossOriginResourcePolicy::Allowed,
    }
}

/// <https://html.spec.whatwg.org/multipage/#schemelessly-same-site>
fn is_schemelessly_same_site(site_a: &ImmutableOrigin, site_b: &ImmutableOrigin) -> bool {
    // Step 1. If A and B are the same opaque origin, then return true.
    if !site_a.is_tuple() && !site_b.is_tuple() && site_a == site_b {
        return true;
    }

    // Step 2. If A and B are both tuple origins:
    // Step 2.1. Let hostA be A's host, and let hostB be B's host.
    if let (Some(host_a), Some(host_b)) = (site_a.host(), site_b.host()) {
        // Step 2.2. If hostA equals hostB and hostA's registrable domain is null, then return true.
        let (Host::Domain(domain_a), Host::Domain(domain_b)) = (host_a, host_b) else {
            return host_a == host_b;
        };
        if pub_suffix(domain_a) == domain_a || pub_suffix(domain_b) == domain_b {
            return host_a == host_b;
        }

        // Step 2.3. If hostA's registrable domain equals hostB's registrable domain and is non-null,
        // then return true.
        if reg_suffix(domain_a) == reg_suffix(domain_b) {
            return true;
        }
    }

    // Step 3. Return false.
    false
}
