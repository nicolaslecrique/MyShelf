//! Integration tests: they use the app only from outside, as a client would.
//!
//! Most serve the app over real HTTP inside the test process (`support.rs`)
//! and talk to it as an MCP client, logged in through a fake identity provider
//! (`provider.rs`). WHY in the test process, not by running the `myshelf`
//! binary: no process to start, wait for and stop, and the config is passed as
//! a value. Requests still go through a real socket, exactly as from Claude.
//! Only what the binary alone does (config loading, logs, signals) is tested by
//! running it, in `binary.rs`.
//!
//! Tests that need a database are `#[sqlx::test(migrations = false)]`: each
//! gets an empty database of its own (its `PgPool` argument), created in the
//! PostgreSQL server at `DATABASE_URL` (`just db`'s, see the justfile). sqlx
//! deletes it after a passing test, or at the next run. `migrations = false`:
//! the app migrates it itself when it starts, as in production.
//!
//! WHY a folder with a `main.rs`: Cargo compiles every top-level file in
//! `tests/` as its own test crate, but a folder with a `main.rs` as one crate.
//! So all tests build into one binary, the helpers are shared by the test
//! modules without being exported, and an unused one gets a warning.

mod provider;
mod support;

mod auth;
mod binary;
mod items;
mod mcp;
mod shelves;
