// The `myshelf` program: loads the configuration, then serves the app built by
// `lib.rs` until it is asked to stop.

use std::process::ExitCode;

use anyhow::Context;
use myshelf::config::Config;

// `#[tokio::main]` turns `async fn main` into a normal `main` that starts the tokio
// async runtime. Rust doesn't ship with one; `async` functions need a runtime to
// execute them. We need async because a server spends most of its time waiting
// on the network, and async lets one thread juggle many connections.
#[tokio::main]
// `anyhow::Result`: the error can be of any type (e.g. port already in use), and
// `.context(...)` adds what was being done when it happened. Returning an `Err`
// from main makes Rust print it to stderr and exit with a non-zero code: only
// for errors that happen before logging is set up.
async fn main() -> anyhow::Result<ExitCode> {
    let config = Config::load().context("config")?;
    myshelf::logging::init(&config)?;
    if let Err(e) = run(&config).await {
        // Logged as one JSON line, like everything else, so that the log
        // platform keeps it whole. `{:#}`: the error and its causes on one line.
        let error = format!("{e:#}");
        tracing::error!(error, "fatal");
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

/// Serves the app until the process is asked to stop.
async fn run(config: &Config) -> anyhow::Result<()> {
    // The log field is named after the variable. (Computed first: coverage
    // reports expressions written inside `tracing` macros as missed even when
    // they run.)
    let version = env!("CARGO_PKG_VERSION");
    tracing::info!(version, "starting");

    let app = myshelf::app(config).await?;

    // Open a TCP socket and start listening.
    // - 127.0.0.1 = localhost only: other machines can't connect (safer for dev;
    //   use 0.0.0.0 to accept outside connections).
    // - `.await` pauses this function until the OS finishes the bind, without
    //   blocking the thread.
    // - `?` = "if this returned an Err, return that error from `main` right now;
    //   otherwise unwrap the Ok value". It's Rust's short form of error handling.
    // The address comes from the configuration (see `Config`).
    let addr = &config.listen_address;
    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Logs that the server is up and which URL to give your MCP client.
    // `tracing::info!` (the `!` marks a macro) records an event with named
    // fields; `logging.rs` decides how it is written.
    let url = format!("http://{addr}/mcp");
    tracing::info!(url, "listening");

    // Run the HTTP server: accept connections and route them through `app`.
    // This future runs until the process is asked to stop or an error occurs.
    // `with_graceful_shutdown`: when the given future completes, stop accepting new
    // connections and let in-flight requests finish before returning.
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("stopped");
    Ok(())
}

/// Resolves when the process is asked to stop.
///
/// Why this exists: on scale-down or redeploy, Scaleway sends SIGTERM and, if the
/// process is still alive after a grace period, SIGKILLs it (cutting off any
/// in-flight request). In a container our process is PID 1, and Linux ignores
/// SIGTERM for PID 1 unless a handler is installed, so without this the server
/// would never react and would always be killed the hard way.
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let mut sigterm = signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");
    let signal = tokio::select! {
        _ = sigterm.recv() => "SIGTERM",
        // Ctrl-C (SIGINT), so stopping the server locally also exits cleanly.
        _ = tokio::signal::ctrl_c() => "SIGINT",
    };
    tracing::info!(signal, "shutting down, finishing in-flight requests");
}
