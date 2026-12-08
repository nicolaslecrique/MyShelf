// The PostgreSQL database. This is the only module that talks to it: the rest
// of the app calls the methods of `Db` (and `Tx`) and never writes SQL (see
// specs.md, "Architecture").
//
// Queries use sqlx's macros (`query_scalar!`...), which check the SQL against
// the schema at compile time. To compile without a database, they read the
// query descriptions committed in `.sqlx/`: after changing a query or a
// migration, run `just sqlx-prepare` (see README "Database").
//
// Every query on a user's data takes the user's id and only touches rows that
// belong to them (specs.md, "Data isolation").

use anyhow::Context;
use secrecy::ExposeSecret;
use sqlx::Postgres;
use sqlx::postgres::{PgPool, PgPoolOptions};

use crate::config::DatabaseConfig;

mod shelves;
mod users;

pub use shelves::{ShelfFields, ShelfRow, ShelfSummaryRow};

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
    /// Connects, then applies the migrations the database doesn't have yet
    /// (`migrations/`, embedded in the binary).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached or a migration fails.
    pub async fn connect(config: &DatabaseConfig) -> anyhow::Result<Self> {
        let pool = PgPoolOptions::new()
            // A Serverless SQL Database caps connections by its size.
            .max_connections(5)
            .connect(config.url.expose_secret())
            .await
            .context("connecting")?;
        sqlx::migrate!()
            .run(&pool)
            .await
            .context("applying migrations")?;
        Ok(Self { pool })
    }

    /// Starts a transaction.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn begin(&self) -> Result<Tx, sqlx::Error> {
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
    pub async fn commit(self) -> Result<(), sqlx::Error> {
        self.tx.commit().await
    }
}
