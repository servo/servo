/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::fmt;

/// An error reported by an SQL implementation, or by converting values.
#[derive(Debug)]
pub enum Error {
    /// [`crate::Transaction::query_row`] found no rows.
    QueryReturnedNoRows,
    Other(Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    pub fn new(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Error::Other(error.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::QueryReturnedNoRows => formatter.write_str("Query returned no rows"),
            Error::Other(error) => fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::QueryReturnedNoRows => None,
            // `Other` displays as the wrapped error, so the wrapped error
            // isn't its own source, as with `#[error(transparent)]` in
            // thiserror.
            Error::Other(error) => error.source(),
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Turns [`Error::QueryReturnedNoRows`] into `None`.
pub trait OptionalExtension<T> {
    fn optional(self) -> Result<Option<T>>;
}

impl<T> OptionalExtension<T> for Result<T> {
    fn optional(self) -> Result<Option<T>> {
        match self {
            Ok(value) => Ok(Some(value)),
            Err(Error::QueryReturnedNoRows) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
