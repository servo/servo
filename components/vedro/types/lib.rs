/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Types from the [Storage Standard](https://storage.spec.whatwg.org/) that are shared between
//! a storage backend and the code that uses it.
//!
//! This crate has no dependencies by default. Enable the `serde` feature to serialize the types.

#![forbid(unsafe_code)]

use std::str::FromStr;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// <https://storage.spec.whatwg.org/#storage-type>
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub enum StorageType {
    Local,
    Session,
}

impl StorageType {
    pub fn as_str(&self) -> &str {
        match self {
            StorageType::Local => "local",
            StorageType::Session => "session",
        }
    }
}

/// <https://storage.spec.whatwg.org/#bucket-mode>
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub enum BucketMode {
    /// It is initially "best-effort".
    #[default]
    BestEffort,
    Persistent,
}

impl BucketMode {
    pub fn as_str(&self) -> &str {
        match self {
            BucketMode::BestEffort => "best-effort",
            BucketMode::Persistent => "persistent",
        }
    }
}

impl FromStr for BucketMode {
    type Err = ();

    /// <https://storage.spec.whatwg.org/#bucket-mode>
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "best-effort" => Ok(BucketMode::BestEffort),
            "persistent" => Ok(BucketMode::Persistent),
            _ => Err(()),
        }
    }
}

/// <https://storage.spec.whatwg.org/#storage-identifier>
#[derive(Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub enum StorageIdentifier {
    Caches,
    IndexedDB,
    LocalStorage,
    ServiceWorkerRegistrations,
    SessionStorage,
}

impl StorageIdentifier {
    pub fn as_str(&self) -> &str {
        match self {
            StorageIdentifier::Caches => "caches",
            StorageIdentifier::IndexedDB => "indexeddb",
            StorageIdentifier::LocalStorage => "localstorage",
            StorageIdentifier::ServiceWorkerRegistrations => "serviceworkerregistration",
            StorageIdentifier::SessionStorage => "sessionstorage",
        }
    }
}
