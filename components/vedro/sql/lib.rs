/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! A small SQL database API, so that vedro can be used with different SQL
//! implementations, and so that database failures can be simulated in tests.
//!
//! The API follows rusqlite, so code written for rusqlite mostly works
//! unchanged: connections, transactions, `execute`, `query_row`, `prepare`
//! with `query_map`, `row.get` and `optional` work the same way, with the
//! same parameter forms (`[]`, arrays and tuples). It only covers what vedro
//! needs, and will grow with it.
//!
//! SQL implementations implement [`Provider`] and the traits in [`backend`].
//!
//! # Example
//!
//! ```
//! use vedro_sql::{Connection, OptionalExtension, Result};
//!
//! fn store(connection: &mut Connection, key: &str, size: i64) -> Result<()> {
//!     let transaction = connection.transaction()?;
//!     transaction.execute(
//!         "INSERT INTO disk_cache (key, size) VALUES (?1, ?2)
//!          ON CONFLICT (key) DO UPDATE SET size = excluded.size",
//!         (key, size),
//!     )?;
//!     transaction.commit()
//! }
//!
//! fn size_of(connection: &mut Connection, key: &str) -> Result<Option<i64>> {
//!     let transaction = connection.transaction()?;
//!     transaction
//!         .query_row(
//!             "SELECT size FROM disk_cache WHERE key = ?1",
//!             [key],
//!             |row| row.get(0),
//!         )
//!         .optional()
//! }
//!
//! fn oldest_first(connection: &mut Connection) -> Result<Vec<(String, i64)>> {
//!     let transaction = connection.transaction()?;
//!     let mut statement = transaction
//!         .prepare("SELECT key, size FROM disk_cache ORDER BY insertion_timestamp ASC")?;
//!     let entries = statement
//!         .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
//!         .collect();
//!     entries
//! }
//! ```

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::path::Path;
use std::sync::Arc;

pub mod backend;
pub mod conformance;
mod error;
mod types;

pub use error::{Error, OptionalExtension, Result};
pub use types::{FromSql, Params, RowIndex, ToSql, Value, ValueRef};

/// Opens database connections. Implemented by SQL implementations.
pub trait Provider: Send + Sync {
    /// Opens the database at `path`, creating it if needed.
    fn open(&self, path: &Path) -> Result<Connection>;

    /// Opens a new database in memory.
    fn open_in_memory(&self) -> Result<Connection>;
}

/// Lets a shared provider be passed as `&provider`.
impl<P: Provider + ?Sized> Provider for Arc<P> {
    fn open(&self, path: &Path) -> Result<Connection> {
        (**self).open(path)
    }

    fn open_in_memory(&self) -> Result<Connection> {
        (**self).open_in_memory()
    }
}

/// A connection to a database.
pub struct Connection(Box<dyn backend::Connection>);

impl Connection {
    /// Wraps a connection of an SQL implementation.
    pub fn new(connection: Box<dyn backend::Connection>) -> Self {
        Connection(connection)
    }

    /// Returns the connection of the SQL implementation, for example to wrap
    /// it in another one.
    pub fn into_inner(self) -> Box<dyn backend::Connection> {
        self.0
    }

    /// Executes a single statement and returns the number of changed rows.
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        params.bind(|params| self.0.execute(sql, params))
    }

    /// Starts a deferred transaction. Dropping it without committing rolls it
    /// back.
    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(Transaction {
            transaction: self.0.transaction()?,
            changes: Cell::new(0),
        })
    }
}

/// A transaction on a [`Connection`].
pub struct Transaction<'a> {
    transaction: Box<dyn backend::Transaction + 'a>,
    changes: Cell<u64>,
}

impl Transaction<'_> {
    /// Executes a single statement and returns the number of changed rows.
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> Result<usize> {
        let changes = params.bind(|params| self.transaction.execute(sql, params))?;
        self.changes.set(changes as u64);
        Ok(changes)
    }

    /// Returns the number of rows changed by the last
    /// [`Transaction::execute`].
    pub fn changes(&self) -> u64 {
        self.changes.get()
    }

    /// Executes a single statement and maps its first result row with `f`.
    /// Fails with [`Error::QueryReturnedNoRows`] if there is none. Only the
    /// first row is read.
    pub fn query_row<T, P, F>(&self, sql: &str, params: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        let mut f = Some(f);
        let mut result = None;
        params.bind(|params| {
            self.transaction.query_row(sql, params, &mut |row| {
                if let Some(f) = f.take() {
                    result = Some(f(&Row(row)));
                }
                Ok(())
            })
        })?;
        result.unwrap_or(Err(Error::QueryReturnedNoRows))
    }

    /// Prepares a single statement. Implementations cache prepared statements,
    /// so preparing the same SQL again is cheap. Invalid SQL fails here or
    /// when the statement is executed, depending on the implementation.
    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        Ok(Statement(self.transaction.prepare(sql)?))
    }

    pub fn commit(self) -> Result<()> {
        self.transaction.commit()
    }
}

/// A statement prepared with [`Transaction::prepare`].
pub struct Statement<'a>(Box<dyn backend::Statement + 'a>);

impl Statement<'_> {
    /// Executes the statement. Its result rows are read one at a time, as
    /// [`Rows::next`] is called.
    pub fn query<P: Params>(&mut self, params: P) -> Result<Rows<'_>> {
        Ok(Rows {
            rows: params.bind(|params| self.0.query(params))?,
            done: false,
        })
    }

    /// Executes the statement and returns an iterator that maps each result
    /// row with `f`. Rows are read one at a time, as the iterator is advanced.
    pub fn query_map<T, P, F>(&mut self, params: P, f: F) -> Result<MappedRows<'_, F>>
    where
        P: Params,
        F: FnMut(&Row<'_>) -> Result<T>,
    {
        Ok(MappedRows {
            rows: self.query(params)?,
            f,
        })
    }
}

/// The result rows of [`Statement::query`].
pub struct Rows<'a> {
    rows: Box<dyn backend::Rows + 'a>,
    /// Whether the rows ended or reading them failed, so the implementation
    /// isn't asked for more.
    done: bool,
}

impl Rows<'_> {
    /// Reads the next row. Returns `None` when there are no more rows. After
    /// an error, there are no more rows either.
    ///
    /// This is not an [`Iterator`], because the row borrows from `self`.
    #[expect(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Row<'_>>> {
        if self.done {
            return Ok(None);
        }
        match self.rows.advance() {
            Ok(true) => Ok(Some(Row(&*self.rows))),
            Ok(false) => {
                self.done = true;
                Ok(None)
            },
            Err(error) => {
                self.done = true;
                Err(error)
            },
        }
    }
}

/// The rows returned by [`Statement::query_map`]. After an error reading a
/// row, the iterator ends. An error returned by the mapping function doesn't
/// end it.
pub struct MappedRows<'a, F> {
    rows: Rows<'a>,
    f: F,
}

impl<T, F> Iterator for MappedRows<'_, F>
where
    F: FnMut(&Row<'_>) -> Result<T>,
{
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        match self.rows.next() {
            Ok(Some(row)) => Some((self.f)(&row)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        }
    }
}

/// A result row.
pub struct Row<'a>(&'a dyn backend::Rows);

impl Row<'_> {
    /// Returns the value of a column, converted to `T`.
    pub fn get<I: RowIndex, T: FromSql>(&self, index: I) -> Result<T> {
        T::from_sql(self.get_ref(index)?)
    }

    /// Returns the value of a column without converting it. Text is borrowed,
    /// so this doesn't copy it.
    pub fn get_ref<I: RowIndex>(&self, index: I) -> Result<ValueRef<'_>> {
        self.0.get(index.index())
    }
}
