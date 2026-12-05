# Single source of truth for all checks, used by both CI and local runs.

# sqlx's query macros compile against the query descriptions committed in
# .sqlx/, never against a live database, even if DATABASE_URL is set.
# `cargo sqlx prepare` (below) overrides this to regenerate them.
export SQLX_OFFLINE := "true"

# The local database started by `just db` (compose.yaml, myshelf.toml).
local_db := "postgres://myshelf:myshelf@127.0.0.1:5432/myshelf"

# Dev loop: quick checks, cheapest first, fail fast.
check: fmt clippy test

# Before committing: everything CI runs (its jobs call these same recipes).
# `sqlx-check` uses the local database, which `db` starts and leaves running.
full-check: fmt clippy coverage db sqlx-check deny

fmt:
    cargo fmt --all -- --check

clippy:
    cargo clippy --all-targets --all-features --locked -- -D warnings

test:
    cargo test --all-features --locked

# Runs the tests under coverage (needs cargo-llvm-cov) and fails if line coverage
# drops below 95%. Stable Rust can't exclude code from coverage, so it's a floor.
# Slower than `test`: cargo-llvm-cov rebuilds the crate from scratch on every
# run, so stale artifacts can't skew the number.
coverage:
    cargo llvm-cov --all-features --locked --show-missing-lines --fail-under-lines 95

# Licenses, advisories, banned/unknown sources (needs cargo-deny).
deny:
    cargo deny check

# Start the MCP server (built-in defaults, overridden by myshelf.toml if present).
run:
    cargo run

# Start the local database (compose.yaml) and wait until it accepts connections.
# It keeps running, and its data is kept in a Docker volume.
db:
    docker compose up --detach --wait

# Stop the local database. Its data is kept: `docker compose down --volumes`
# deletes it.
db-stop:
    docker compose down

# After changing a query or a migration: migrate the local database, then
# regenerate .sqlx/ (commit it). Needs sqlx-cli (scripts/setup-dev.sh).
sqlx-prepare: db
    DATABASE_URL={{local_db}} sqlx migrate run
    DATABASE_URL={{local_db}} cargo sqlx prepare -- --all-targets --all-features

# Fails if .sqlx/ doesn't match the queries and migrations. Needs a database
# (CI passes its own): it is migrated first.
sqlx-check database_url=local_db:
    DATABASE_URL={{database_url}} sqlx migrate run
    DATABASE_URL={{database_url}} cargo sqlx prepare --check -- --all-targets --all-features

# Build the production Docker image.
docker-build:
    docker build -t myshelf .

# Run terraform in infra/scaleway, e.g. `just tf plan`. The state backend speaks
# S3 and only reads the AWS_* names, so it gets the Scaleway key under them.
tf *args:
    AWS_ACCESS_KEY_ID="$SCW_ACCESS_KEY" AWS_SECRET_ACCESS_KEY="$SCW_SECRET_KEY" terraform -chdir=infra/scaleway {{args}}

# Once per checkout: download the provider and connect to the state bucket.
tf-init: (tf "init" "-backend-config=backend.tfbackend")

# Deploy the image CI published for the current commit to Scaleway (HEAD must
# be pushed to main and its CI run green; see README).
deploy: (tf "apply" "-var" "image_tag=$(git rev-parse HEAD)")
