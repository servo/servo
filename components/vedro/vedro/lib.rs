/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! A storage backend for the [Storage Standard](https://storage.spec.whatwg.org/) and the web
//! storage APIs built on it.
//!
//! The backend has no dependency on any engine's IPC, threading or DOM types. It currently
//! contains the client storage registry.

#![forbid(unsafe_code)]

mod registry;

pub use registry::{RegistryEngine, Shed, SqliteEngine};

#[derive(Debug)]
pub enum ClientStorageError<T> {
    BottleAlreadyExists,
    BucketDoesNotExist,
    DatabaseAlreadyExists,
    DatabaseDoesNotExist,
    DirectoryCreationFailed,
    DirectoryDeletionFailed,
    SessionStorageRequiresWindow,
    Internal(T),
}

impl<T> From<T> for ClientStorageError<T> {
    fn from(err: T) -> Self {
        ClientStorageError::Internal(err)
    }
}
