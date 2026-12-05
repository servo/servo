# vedro

A storage backend for the [Storage Standard](https://storage.spec.whatwg.org/)
and the web storage APIs built on it. It is organized around storage buckets,
the unit the standard is built around.

The backend has no dependency on Servo's IPC, threading or DOM types. Servo
uses it from `components/storage`, which receives requests from script and
calls the backend. Keeping the backend separate makes it possible to test
storage behaviour directly, without threads or channels, and keeps the storage
logic apart from how requests reach it.

## Crates

- `types` (`vedro-types`): plain types shared between the backend and the code
  that uses it, such as script. No dependencies by default; the `serde` feature
  makes the types serializable.
- `vedro` (`vedro`): the backend itself. It currently contains the client
  storage registry, which keeps track of sheds, shelves, buckets and bottles in
  SQLite.
- `sql` (`vedro-sql`): a small SQL API that the backend uses instead of a
  specific SQL library. It follows rusqlite, plain SQL with bound parameters.
  The crate documentation has examples.
- `backends/sqlite` (`vedro-sqlite`): the default implementation of
  `vedro-sql`, on top of rusqlite.

## Status

Backend code is moving here from `components/storage` step by step, with small
cleanups before and after each move to keep it easy to review. The registry
will be changed to use `vedro-sql`, and an implementation for OpenHarmony's RDB
may follow. The IndexedDB backend will follow the same path.
See [#50077](https://github.com/servo/servo/issues/50077) for the plan.
