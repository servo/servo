/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! An implementation of [`vedro_sql`] on top of SQLite, using rusqlite.

#![forbid(unsafe_code)]

use std::path::Path;

use rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use rusqlite::types::{ToSqlOutput, ValueRef as SqliteValueRef};
use rusqlite::{CachedStatement, ToSql, params_from_iter};
use vedro_sql::{Connection, Error, Provider, Result, ValueRef, backend};

/// How many prepared statements each connection keeps. rusqlite keeps 16 by
/// default, which is fewer than vedro uses, so statements would be prepared
/// again and again.
const STATEMENT_CACHE_CAPACITY: usize = 128;

/// Opens SQLite databases.
pub struct SqliteProvider;

impl Provider for SqliteProvider {
    fn open(&self, path: &Path) -> Result<Connection> {
        let connection = rusqlite::Connection::open(path).map_err(Error::new)?;
        Ok(wrap(connection))
    }

    fn open_in_memory(&self) -> Result<Connection> {
        let connection = rusqlite::Connection::open_in_memory().map_err(Error::new)?;
        Ok(wrap(connection))
    }
}

fn wrap(connection: rusqlite::Connection) -> Connection {
    connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
    Connection::new(Box::new(SqliteConnection(connection)))
}

struct SqliteConnection(rusqlite::Connection);

impl backend::Connection for SqliteConnection {
    fn execute(&self, sql: &str, params: &[ValueRef<'_>]) -> Result<usize> {
        execute(&self.0, sql, params)
    }

    fn transaction(&mut self) -> Result<Box<dyn backend::Transaction + '_>> {
        let transaction = self.0.transaction().map_err(Error::new)?;
        Ok(Box::new(SqliteTransaction(transaction)))
    }
}

struct SqliteTransaction<'a>(rusqlite::Transaction<'a>);

impl backend::Transaction for SqliteTransaction<'_> {
    fn execute(&self, sql: &str, params: &[ValueRef<'_>]) -> Result<usize> {
        execute(&self.0, sql, params)
    }

    fn prepare(&self, sql: &str) -> Result<Box<dyn backend::Statement + '_>> {
        let statement = self.0.prepare_cached(sql).map_err(Error::new)?;
        Ok(Box::new(SqliteStatement(statement)))
    }

    fn query_row(
        &self,
        sql: &str,
        params: &[ValueRef<'_>],
        row: &mut dyn FnMut(&dyn backend::Rows) -> Result<()>,
    ) -> Result<bool> {
        // The same as the default implementation, without allocating.
        let mut statement = self.0.prepare_cached(sql).map_err(Error::new)?;
        let rows = statement
            .query(params_from_iter(params.iter().map(SqliteParam)))
            .map_err(Error::new)?;
        let mut rows = SqliteRows(rows);
        if !backend::Rows::advance(&mut rows)? {
            return Ok(false);
        }
        row(&rows)?;
        Ok(true)
    }

    fn commit(self: Box<Self>) -> Result<()> {
        self.0.commit().map_err(Error::new)
    }
}

fn execute(connection: &rusqlite::Connection, sql: &str, params: &[ValueRef<'_>]) -> Result<usize> {
    let mut statement = connection.prepare_cached(sql).map_err(Error::new)?;
    statement
        .execute(params_from_iter(params.iter().map(SqliteParam)))
        .map_err(Error::new)
}

struct SqliteStatement<'a>(CachedStatement<'a>);

impl backend::Statement for SqliteStatement<'_> {
    fn query(&mut self, params: &[ValueRef<'_>]) -> Result<Box<dyn backend::Rows + '_>> {
        // SQLite copies bound text, so `params` doesn't have to outlive this.
        let rows = self
            .0
            .query(params_from_iter(params.iter().map(SqliteParam)))
            .map_err(Error::new)?;
        Ok(Box::new(SqliteRows(rows)))
    }
}

struct SqliteRows<'a>(rusqlite::Rows<'a>);

impl backend::Rows for SqliteRows<'_> {
    fn advance(&mut self) -> Result<bool> {
        self.0.advance().map_err(Error::new)?;
        Ok(self.0.get().is_some())
    }

    fn get(&self, index: usize) -> Result<ValueRef<'_>> {
        let Some(row) = self.0.get() else {
            return Err(Error::new("No current row"));
        };
        match row.get_ref(index).map_err(Error::new)? {
            SqliteValueRef::Null => Ok(ValueRef::Null),
            SqliteValueRef::Integer(value) => Ok(ValueRef::Integer(value)),
            value @ SqliteValueRef::Text(_) => {
                Ok(ValueRef::Text(value.as_str().map_err(Error::new)?))
            },
            value => Err(Error::new(format!(
                "Unsupported column type {} at index {index}",
                value.data_type()
            ))),
        }
    }
}

/// Binds a parameter without copying it.
struct SqliteParam<'a, 'b>(&'a ValueRef<'b>);

impl ToSql for SqliteParam<'_, '_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::Borrowed(match *self.0 {
            ValueRef::Null => SqliteValueRef::Null,
            ValueRef::Integer(value) => SqliteValueRef::Integer(value),
            ValueRef::Text(value) => SqliteValueRef::Text(value.as_bytes()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use vedro_sql::conformance;

    use super::SqliteProvider;

    #[test]
    fn conformance() {
        let dir = tempfile::tempdir().unwrap();
        let report = conformance::run(&SqliteProvider, dir.path());
        assert!(report.passed(), "{report}");
    }
}
