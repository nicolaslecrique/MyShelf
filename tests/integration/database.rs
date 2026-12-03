//! [`TestDatabase`]: an empty PostgreSQL database for one test.
//!
//! All tests share one PostgreSQL server, and each test gets its own database
//! in it. For the app, that is as isolated as a server of its own (its tables
//! and its migration history live in its database), but a database is created
//! in milliseconds, where a server takes ~1.5 s to start, slower still when
//! every test starts one at the same time.
//!
//! The server is a Docker container kept between test runs, so that runs don't
//! wait for it to start either. (Removing it at the end of a run isn't
//! possible anyway: testcontainers removes a container when its handle is
//! dropped, and a handle shared by all tests would live in a `static`, which
//! never is.) It is named after `CONTAINER_NAME`: `docker rm -f
//! myshelf-tests-postgres-18` removes it, and the next run creates it again.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::{AssertSqlSafe, Connection, PgConnection};
use testcontainers_modules::{
    postgres::Postgres,
    testcontainers::{ImageExt, ReuseDirective, runners::AsyncRunner},
};
use tokio::sync::OnceCell;

/// PostgreSQL 18, like the deployment (see compose.yaml). The version is part
/// of the container's name, so a container of another version isn't reused:
/// change both together.
const IMAGE_TAG: &str = "18-alpine";
const CONTAINER_NAME: &str = "myshelf-tests-postgres-18";

/// A test database older than this is left over from a run that was stopped
/// before it could delete it (e.g. with Ctrl-C). No run lasts that long.
const LEFTOVER_AGE: Duration = Duration::from_hours(1);

/// The shared server, `postgres://user:password@host:port` (no database name):
/// started by the first test that needs it, then used by all the others.
static SERVER: OnceCell<String> = OnceCell::const_new();

/// An empty database, deleted when this is dropped (at the end of the test,
/// even a failed one).
pub struct TestDatabase {
    name: String,
    url: String,
}

impl TestDatabase {
    /// Creates an empty database. The app migrates it when it starts.
    pub async fn create() -> Self {
        let server = SERVER.get_or_init(start_server).await;
        // Unique, even across test runs going on at the same time, and dated,
        // for `delete_leftovers`.
        let name = format!("test_{}_{}", unix_time(), uuid::Uuid::new_v4().simple());
        execute(server, format!("CREATE DATABASE {name}"))
            .await
            .unwrap();
        let url = format!("{server}/{name}");
        Self { name, url }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Deletes the database, closing the app's connections to it: an outage,
    /// as far as the app can tell.
    pub async fn delete(&self) {
        let server = SERVER.get().unwrap();
        execute(server, drop_database(&self.name)).await.unwrap();
    }

    /// A connection, to check what the app stored.
    async fn connect(&self) -> PgConnection {
        PgConnection::connect(&self.url).await.unwrap()
    }

    /// Runs `sql`, a query returning one number (e.g. `SELECT count(*) ...`).
    pub async fn count(&self, sql: &'static str) -> i64 {
        let mut connection = self.connect().await;
        sqlx::query_scalar(sql)
            .fetch_one(&mut connection)
            .await
            .unwrap()
    }

    /// The user linked to the identity `subject` at `issuer`, if any.
    pub async fn user_id(&self, issuer: &str, subject: &str) -> Option<uuid::Uuid> {
        let mut connection = self.connect().await;
        sqlx::query_scalar("SELECT user_id FROM user_identities WHERE issuer = $1 AND subject = $2")
            .bind(issuer)
            .bind(subject)
            .fetch_optional(&mut connection)
            .await
            .unwrap()
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let server = SERVER.get().unwrap().clone();
        let sql = drop_database(&self.name);
        // `drop` can't `.await`, and blocking on the test's own runtime from
        // inside it would deadlock: run the query on a thread of its own, with
        // its own runtime. Errors are ignored: a panic while the test is
        // already panicking would abort the whole run, and `delete_leftovers`
        // deletes what is left anyway.
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(execute(&server, sql)).ok();
        })
        .join()
        .ok();
    }
}

/// Starts the shared server, or finds the container a previous run left.
async fn start_server() -> String {
    // Another test run may be creating the container at the same time. Then,
    // for a moment, creating it here fails on the name, but theirs isn't
    // listed yet (Docker reserves the name first), or is listed but not yet
    // published on a port. Trying again a little later finds it ready.
    let mut attempts = 1;
    let server = loop {
        match find_or_start_server().await {
            Ok(server) => break server,
            Err(_) if attempts < 50 => attempts += 1,
            Err(error) => panic!("failed to start PostgreSQL: is Docker running? {error}"),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    wait_until_ready(&server).await;
    delete_leftovers(&server).await;
    server
}

/// The server's address, from the container marked for reuse, created and
/// started if needed.
async fn find_or_start_server() -> Result<String, Box<dyn std::error::Error>> {
    let container = Postgres::default()
        .with_tag(IMAGE_TAG)
        .with_container_name(CONTAINER_NAME)
        .with_reuse(ReuseDirective::Always)
        .start()
        .await?;
    let host = container.get_host().await?;
    let port = container.get_host_port_ipv4(5432).await?;
    // The image's default user and password. Dropping `container` leaves it
    // running: it is marked for reuse.
    Ok(format!("postgres://postgres:postgres@{host}:{port}"))
}

/// Waits until PostgreSQL accepts connections. testcontainers waits for a
/// container it creates, but not for one it reuses, which may have only just
/// been started (after Docker restarted), or created by another test run.
async fn wait_until_ready(server: &str) {
    for _ in 0..300 {
        if PgConnection::connect(&format!("{server}/postgres"))
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("PostgreSQL ({CONTAINER_NAME}) not accepting connections after 30 s");
}

/// Deletes the test databases that earlier runs didn't (see `LEFTOVER_AGE`).
async fn delete_leftovers(server: &str) {
    let mut connection = PgConnection::connect(&format!("{server}/postgres"))
        .await
        .unwrap();
    let names: Vec<String> =
        sqlx::query_scalar(r"SELECT datname FROM pg_database WHERE datname LIKE 'test\_%'")
            .fetch_all(&mut connection)
            .await
            .unwrap();
    let oldest_kept = unix_time() - LEFTOVER_AGE.as_secs();
    for name in names {
        // `test_<unix time>_<random>`, see `TestDatabase::create`.
        let created = name.split('_').nth(1).and_then(|t| t.parse::<u64>().ok());
        if created.is_some_and(|created| created < oldest_kept) {
            execute(server, drop_database(&name)).await.ok();
        }
    }
}

/// Runs `sql` on the server, from its default database (`postgres`). Database
/// names can't be query parameters, so the SQL is built with `format!`: only
/// with names generated in this file.
async fn execute(server: &str, sql: String) -> Result<(), sqlx::Error> {
    let mut connection = PgConnection::connect(&format!("{server}/postgres")).await?;
    sqlx::query(AssertSqlSafe(sql))
        .execute(&mut connection)
        .await?;
    Ok(())
}

/// Deletes database `name`, even with connections open (they are closed).
fn drop_database(name: &str) -> String {
    format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)")
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
