/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The traits that SQL implementations implement. Code that uses databases
//! uses the types at the crate root instead.

use crate::{Result, ValueRef};

/// A connection to a database.
pub trait Connection: Send {
    /// Executes a single statement and returns the number of changed rows.
    fn execute(&self, sql: &str, params: &[ValueRef<'_>]) -> Result<usize>;

    /// Starts a deferred transaction. Dropping it without committing must roll
    /// it back.
    fn transaction(&mut self) -> Result<Box<dyn Transaction + '_>>;
}

/// A transaction on a connection.
pub trait Transaction {
    /// Executes a single statement and returns the number of changed rows.
    fn execute(&self, sql: &str, params: &[ValueRef<'_>]) -> Result<usize>;

    /// Prepares a single statement. Implementations should cache prepared
    /// statements, so that preparing the same SQL again is cheap.
    /// Implementations without a separate preparation step can keep the SQL
    /// and run it in [`Statement::query`], and report invalid SQL there.
    fn prepare(&self, sql: &str) -> Result<Box<dyn Statement + '_>>;

    /// Executes a single statement and calls `row` with its first result row,
    /// if there is one. Returns whether there was one.
    ///
    /// This is [`Transaction::prepare`] and [`Statement::query`] followed by
    /// one [`Rows::advance`], which is what the default implementation does.
    /// Implementations can override it to avoid allocating for each query.
    fn query_row(
        &self,
        sql: &str,
        params: &[ValueRef<'_>],
        row: &mut dyn FnMut(&dyn Rows) -> Result<()>,
    ) -> Result<bool> {
        let mut statement = self.prepare(sql)?;
        let mut rows = statement.query(params)?;
        if !rows.advance()? {
            return Ok(false);
        }
        row(&*rows)?;
        Ok(true)
    }

    fn commit(self: Box<Self>) -> Result<()>;
}

/// A prepared statement.
pub trait Statement {
    /// Binds `params` and starts executing the statement. Implementations copy
    /// what they need from `params`, so they don't have to outlive this call.
    fn query(&mut self, params: &[ValueRef<'_>]) -> Result<Box<dyn Rows + '_>>;
}

/// The result rows of a query, read one at a time.
pub trait Rows {
    /// Steps to the next row. Returns `false` when there are no more rows.
    fn advance(&mut self) -> Result<bool>;

    /// Returns the value of the column at `index` in the current row. The
    /// value is valid until the next call to [`Rows::advance`].
    fn get(&self, index: usize) -> Result<ValueRef<'_>>;
}
