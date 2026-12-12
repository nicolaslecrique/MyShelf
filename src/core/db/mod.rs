// The PostgreSQL database. This is the only module that talks to it: the core
// calls the methods of `Db` (and `Tx`) and never writes SQL (see specs.md,
// "Architecture"). It is private to the core (`core::db`), so the MCP tools
// and the REST API can't reach the database without going through the core.
//
// Queries use sqlx's macros (`query_scalar!`...), which check the SQL against
// the schema at compile time. To compile without a database, they read the
// query descriptions committed in `.sqlx/`: after changing a query or a
// migration, run `just sqlx-prepare` (see README "Database").
//
// Every query on a user's data takes the user's id and only touches rows that
// belong to them (specs.md, "Data isolation").

use std::fmt;

use anyhow::Context;
use secrecy::ExposeSecret;
use sqlx::Postgres;
use sqlx::postgres::{PgPool, PgPoolOptions};

use crate::config::DatabaseConfig;

mod shelves;
mod users;

pub use shelves::{ShelfFields, ShelfRow, ShelfSummaryRow};

/// A failed database call. The core only reports it as a storage failure,
/// and logs its cause (`source`), without knowing sqlx.
#[derive(Debug)]
pub struct Error(sqlx::Error);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The cause is the `source`: `{:#}` (anyhow) prints both, once each.
        f.write_str("database call failed")
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self(error)
    }
}

/// A pool of connections to the database, shared by all requests. Cheap to
/// clone: clones share the same pool.
#[derive(Clone)]
pub struct Db {
    pool: PgPool,
}

/// A transaction: what is done through it is saved by `commit`, all at once,
/// or not at all if it is dropped before. Lets the core make several calls to
/// the database that must not interleave with another request's (see
/// `lock_user`), without knowing about SQL.
pub struct Tx {
    tx: sqlx::Transaction<'static, Postgres>,
}

impl Db {
    /// Opens the connection pool. Doesn't touch the schema: see `migrate`.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn connect(config: &DatabaseConfig) -> anyhow::Result<Self> {
        let pool = PgPoolOptions::new()
            // A Serverless SQL Database caps connections by its size.
            .max_connections(5)
            .connect(config.url.expose_secret())
            .await
            .context("connecting")?;
        Ok(Self { pool })
    }

    /// Applies the migrations the database doesn't have yet (`migrations/`,
    /// embedded in the binary).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached or a migration fails.
    pub async fn migrate(&self) -> anyhow::Result<()> {
        sqlx::migrate!()
            .run(&self.pool)
            .await
            .context("applying migrations")
    }

    /// Starts a transaction.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn begin(&self) -> Result<Tx, Error> {
        Ok(Tx {
            tx: self.pool.begin().await?,
        })
    }
}

impl Tx {
    /// Saves what was done in the transaction.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn commit(self) -> Result<(), Error> {
        Ok(self.tx.commit().await?)
    }
}
