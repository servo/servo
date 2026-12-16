/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Checks that an SQL implementation behaves the way vedro relies on.
//!
//! Every implementation of the traits in this crate should pass these checks.
//! They run as unit tests for the implementations in this repository, and can
//! also be run at runtime, for example to diagnose a platform's SQL
//! implementation on a real device.

use std::fmt;
use std::path::Path;

use crate::{Connection, Error, OptionalExtension, Provider, Result, Value};

/// The outcome of one check.
pub struct Check {
    pub name: &'static str,
    pub result: Result<()>,
}

/// The outcomes of all checks.
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.checks.iter().all(|check| check.result.is_ok())
    }
}

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for check in &self.checks {
            match &check.result {
                Ok(()) => writeln!(formatter, "{}: ok", check.name)?,
                Err(error) => writeln!(formatter, "{}: FAILED: {error}", check.name)?,
            }
        }
        let failed = self
            .checks
            .iter()
            .filter(|check| check.result.is_err())
            .count();
        write!(
            formatter,
            "{} of {} checks passed",
            self.checks.len() - failed,
            self.checks.len()
        )
    }
}

type CheckFn = fn(&dyn Provider, &Path) -> Result<()>;

const CHECKS: &[(&str, CheckFn)] = &[
    ("execute_statement", execute_statement),
    ("round_trip_values", round_trip_values),
    ("changed_rows", changed_rows),
    ("query_without_rows", query_without_rows),
    ("query_many_rows", query_many_rows),
    ("stop_reading_early", stop_reading_early),
    ("invalid_sql_fails", invalid_sql_fails),
    (
        "failed_statement_keeps_transaction",
        failed_statement_keeps_transaction,
    ),
    ("wrong_type_fails", wrong_type_fails),
    ("in_memory", in_memory),
    ("insert_returning", insert_returning),
    ("upsert_returning", upsert_returning),
    ("partial_unique_index", partial_unique_index),
    ("foreign_key_cascade", foreign_key_cascade),
    (
        "commit_persists_across_reopen",
        commit_persists_across_reopen,
    ),
    ("drop_rolls_back", drop_rolls_back),
];

/// Runs all checks. Each check uses its own database file in `dir`, which
/// should be an empty directory that the caller removes afterwards.
pub fn run(provider: &dyn Provider, dir: &Path) -> Report {
    let checks = CHECKS
        .iter()
        .map(|(name, check)| Check {
            name,
            result: check(provider, &dir.join(format!("{name}.db"))),
        })
        .collect();
    Report { checks }
}

fn ensure(condition: bool, message: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::new(message.to_owned()))
    }
}

fn open_with_table(provider: &dyn Provider, path: &Path) -> Result<Connection> {
    let connection = provider.open(path)?;
    connection.execute(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT)",
        [],
    )?;
    Ok(connection)
}

fn count(connection: &mut Connection, sql: &str) -> Result<i64> {
    let transaction = connection.transaction()?;
    transaction.query_row(sql, [], |row| row.get(0))
}

fn execute_statement(provider: &dyn Provider, path: &Path) -> Result<()> {
    open_with_table(provider, path).map(|_| ())
}

fn round_trip_values(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = provider.open(path)?;
    connection.execute(
        "CREATE TABLE items (number INTEGER, text TEXT, missing TEXT)",
        [],
    )?;
    let transaction = connection.transaction()?;
    transaction.execute(
        "INSERT INTO items (number, text, missing) VALUES (?1, ?2, ?3)",
        (-42, "vedro ✓", None::<&str>),
    )?;
    let values: (Value, Value, Value) =
        transaction.query_row("SELECT number, text, missing FROM items", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    ensure(
        values ==
            (
                Value::Integer(-42),
                Value::Text("vedro ✓".to_owned()),
                Value::Null,
            ),
        "Values did not round trip",
    )
}

fn changed_rows(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    for value in ["a", "b", "b"] {
        let changed = transaction.execute("INSERT INTO items (value) VALUES (?1)", [value])?;
        ensure(changed == 1, "An insert did not report one changed row")?;
    }
    let changed =
        transaction.execute("UPDATE items SET value = ?1 WHERE value = ?2", ["c", "b"])?;
    ensure(changed == 2, "An update did not report two changed rows")?;
    let changed = transaction.execute("DELETE FROM items WHERE value = ?1", ["x"])?;
    ensure(
        changed == 0,
        "A delete matching no rows did not report zero",
    )?;
    let changed = transaction.execute("DELETE FROM items WHERE value = ?1", ["c"])?;
    ensure(changed == 2, "A delete did not report two changed rows")
}

fn query_without_rows(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    let id: Option<i64> = transaction
        .query_row("SELECT id FROM items WHERE value = ?1", ["x"], |row| {
            row.get(0)
        })
        .optional()?;
    ensure(id.is_none(), "A query matching no rows returned a row")?;
    let ids = transaction
        .prepare("SELECT id FROM items")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .count();
    ensure(ids == 0, "A query matching no rows returned rows")
}

fn query_many_rows(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    for value in ["a", "b", "c"] {
        transaction.execute("INSERT INTO items (value) VALUES (?1)", [value])?;
    }
    let values = transaction
        .prepare("SELECT value FROM items ORDER BY value")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>>>()?;
    ensure(values == ["a", "b", "c"], "A query did not return all rows")?;
    let first: String =
        transaction.query_row("SELECT value FROM items ORDER BY value", [], |row| {
            row.get(0)
        })?;
    ensure(first == "a", "query_row did not return the first row")
}

fn stop_reading_early(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    for value in ["a", "b", "c"] {
        transaction.execute("INSERT INTO items (value) VALUES (?1)", [value])?;
    }
    let sql = "SELECT value FROM items ORDER BY value";
    {
        let mut statement = transaction.prepare(sql)?;
        let mut rows = statement.query([])?;
        let first = rows
            .next()?
            .map(|row| row.get::<_, String>(0))
            .transpose()?;
        ensure(
            first.as_deref() == Some("a"),
            "A query did not return its first row",
        )?;
    }
    // The statement was left in the middle of its rows. Running it again must start over.
    let values = transaction
        .prepare(sql)?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>>>()?;
    ensure(
        values == ["a", "b", "c"],
        "A query read partly did not start over when run again",
    )?;
    transaction.execute("INSERT INTO items (value) VALUES (?1)", ["d"])?;
    transaction.commit()
}

fn invalid_sql_fails(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    // Implementations may report invalid SQL when preparing or when executing.
    let result = transaction
        .prepare("SELECT missing FROM items")
        .and_then(|mut statement| statement.query([]).map(|_| ()));
    ensure(result.is_err(), "Invalid SQL did not fail")
}

fn failed_statement_keeps_transaction(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = provider.open(path)?;
    connection.execute("CREATE TABLE items (value TEXT UNIQUE)", [])?;
    let transaction = connection.transaction()?;
    transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"])?;
    let duplicate = transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"]);
    ensure(duplicate.is_err(), "A constraint violation was accepted")?;
    transaction.execute("INSERT INTO items (value) VALUES (?1)", ["b"])?;
    transaction.commit()?;
    ensure(
        count(&mut connection, "SELECT COUNT(*) FROM items")? == 2,
        "A failed statement changed what the transaction committed",
    )
}

fn wrong_type_fails(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"])?;
    transaction.query_row("SELECT value FROM items", [], |row| {
        ensure(
            row.get::<_, i64>(0).is_err(),
            "Reading text as an integer did not fail",
        )?;
        ensure(
            row.get::<_, String>(0)? == "a",
            "A column could not be read after a failed conversion",
        )
    })
}

fn in_memory(provider: &dyn Provider, _path: &Path) -> Result<()> {
    let create = "CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT)";
    let mut first = provider.open_in_memory()?;
    first.execute(create, [])?;
    let transaction = first.transaction()?;
    transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"])?;
    transaction.commit()?;
    ensure(
        count(&mut first, "SELECT COUNT(*) FROM items")? == 1,
        "A committed row was missing in memory",
    )?;
    // Every in-memory database is a new, separate one.
    let mut second = provider.open_in_memory()?;
    second.execute(create, [])?;
    ensure(
        count(&mut second, "SELECT COUNT(*) FROM items")? == 0,
        "Two in-memory databases shared their data",
    )
}

fn insert_returning(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    let transaction = connection.transaction()?;
    let first: i64 = transaction.query_row(
        "INSERT INTO items (value) VALUES (?1) RETURNING id",
        ["a"],
        |row| row.get(0),
    )?;
    let second: i64 = transaction.query_row(
        "INSERT INTO items (value) VALUES (?1) RETURNING id",
        ["b"],
        |row| row.get(0),
    )?;
    ensure(
        first != second,
        "INSERT ... RETURNING did not return new ids",
    )?;
    let rows: i64 = transaction.query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))?;
    ensure(rows == 2, "INSERT ... RETURNING did not insert every row")
}

fn upsert_returning(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = provider.open(path)?;
    connection.execute(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, value TEXT UNIQUE)",
        [],
    )?;
    let transaction = connection.transaction()?;
    let sql = "INSERT INTO items (value) VALUES (?1)
               ON CONFLICT(value) DO UPDATE SET value = excluded.value
               RETURNING id";
    let first: i64 = transaction.query_row(sql, ["a"], |row| row.get(0))?;
    let second: i64 = transaction.query_row(sql, ["a"], |row| row.get(0))?;
    ensure(
        first == second,
        "An upsert did not return the existing row's id",
    )
}

fn partial_unique_index(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = provider.open(path)?;
    connection.execute("CREATE TABLE items (kind TEXT NOT NULL, context TEXT)", [])?;
    connection.execute(
        "CREATE UNIQUE INDEX items_kind_idx ON items(kind) WHERE context IS NULL",
        [],
    )?;
    let transaction = connection.transaction()?;
    let sql = "INSERT INTO items (kind, context) VALUES (?1, NULL) ON CONFLICT DO NOTHING";
    ensure(
        transaction.execute(sql, ["local"])? == 1,
        "The first insert was not applied",
    )?;
    ensure(
        transaction.execute(sql, ["local"])? == 0,
        "A conflicting insert was not ignored",
    )?;
    // Rows outside the index's condition don't conflict.
    let sql = "INSERT INTO items (kind, context) VALUES (?1, ?2) ON CONFLICT DO NOTHING";
    for _ in 0..2 {
        ensure(
            transaction.execute(sql, ["local", "context"])? == 1,
            "A row outside a partial index's condition was not inserted",
        )?;
    }
    Ok(())
}

fn foreign_key_cascade(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = provider.open(path)?;
    // vedro enables foreign keys itself when it opens a database, so this checks that enabling
    // them works, not that they are enabled by default.
    connection.execute("PRAGMA foreign_keys = ON", [])?;
    connection.execute("CREATE TABLE parents (id INTEGER PRIMARY KEY)", [])?;
    connection.execute(
        "CREATE TABLE children (
            id INTEGER PRIMARY KEY,
            parent_id INTEGER NOT NULL,
            FOREIGN KEY (parent_id) REFERENCES parents(id) ON DELETE CASCADE
        )",
        [],
    )?;
    {
        let transaction = connection.transaction()?;
        let orphan = transaction.execute("INSERT INTO children (parent_id) VALUES (?1)", [7]);
        ensure(orphan.is_err(), "A row with a missing parent was accepted")?;
    }
    let transaction = connection.transaction()?;
    transaction.execute("INSERT INTO parents (id) VALUES (?1)", [1])?;
    transaction.execute("INSERT INTO children (parent_id) VALUES (?1)", [1])?;
    transaction.execute("DELETE FROM parents WHERE id = ?1", [1])?;
    transaction.commit()?;
    ensure(
        count(&mut connection, "SELECT COUNT(*) FROM children")? == 0,
        "Deleting a parent did not delete its children",
    )
}

fn commit_persists_across_reopen(provider: &dyn Provider, path: &Path) -> Result<()> {
    {
        let mut connection = open_with_table(provider, path)?;
        let transaction = connection.transaction()?;
        transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"])?;
        transaction.commit()?;
    }
    let mut connection = provider.open(path)?;
    ensure(
        count(&mut connection, "SELECT COUNT(*) FROM items")? == 1,
        "A committed row was missing after reopening",
    )
}

fn drop_rolls_back(provider: &dyn Provider, path: &Path) -> Result<()> {
    let mut connection = open_with_table(provider, path)?;
    {
        let transaction = connection.transaction()?;
        transaction.execute("INSERT INTO items (value) VALUES (?1)", ["a"])?;
    }
    ensure(
        count(&mut connection, "SELECT COUNT(*) FROM items")? == 0,
        "Dropping a transaction did not roll it back",
    )
}
