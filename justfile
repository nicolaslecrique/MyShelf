# Single source of truth for all checks, used by both CI and local runs.

# sqlx's query macros compile against the query descriptions committed in
# .sqlx/, never against a live database, even if DATABASE_URL is set.
# `cargo sqlx prepare` (below) overrides this to regenerate them.
export SQLX_OFFLINE := "true"

# The local PostgreSQL server started by `just db` (compose.yaml), without a
# database name.
local_server := "postgres://myshelf:myshelf@127.0.0.1:5432"

# Where the tests' `#[sqlx::test]` creates a database for each test: the
# server above, through its `postgres` database (not the dev one, `myshelf`).
test_server := local_server + "/postgres"

# Dev loop: quick checks, cheapest first, fail fast.
check: fmt clippy test

# Before committing: everything CI runs (its jobs call these same recipes).
full-check: fmt clippy coverage sqlx-check deny

fmt:
    cargo fmt --all -- --check

clippy:
    cargo clippy --all-targets --all-features --locked -- -D warnings

test: db
    DATABASE_URL={{test_server}} cargo test --all-features --locked

# Runs the tests under coverage (needs cargo-llvm-cov) and fails if line coverage
# drops below 95%. Stable Rust can't exclude code from coverage, so it's a floor.
# Slower than `test`: cargo-llvm-cov rebuilds the crate from scratch on every
# run, so stale artifacts can't skew the number.
coverage: db
    DATABASE_URL={{test_server}} cargo llvm-cov --all-features --locked --show-missing-lines --fail-under-lines 95

# Licenses, advisories, banned/unknown sources (needs cargo-deny).
deny:
    cargo deny check

# Start the MCP server (built-in defaults, overridden by myshelf.toml if present).
run:
    cargo run

# Start the local database (compose.yaml) and wait until it accepts connections.
# It keeps running, and its data is kept in a Docker volume. The tests and
# sqlx recipes depend on it, so CI starts it the same way.
db:
    docker compose up --detach --wait

# Stop the local database. Its data is kept: `docker compose down --volumes`
# deletes it.
db-stop:
    docker compose down

# Both sqlx recipes below work in `myshelf_sqlx`, a throwaway database
# recreated from migrations/ each time (`sqlx database reset`), never in the
# dev database (`myshelf`): its migration history may come from another
# branch, and sqlx refuses to migrate it then. Needs sqlx-cli
# (scripts/setup-dev.sh).

# After changing a query or a migration: regenerate .sqlx/ (commit it).
sqlx-prepare: db
    DATABASE_URL={{local_server}}/myshelf_sqlx sqlx database reset -y
    DATABASE_URL={{local_server}}/myshelf_sqlx cargo sqlx prepare -- --all-targets --all-features

# Fails if .sqlx/ doesn't match the queries and migrations.
sqlx-check: db
    DATABASE_URL={{local_server}}/myshelf_sqlx sqlx database reset -y
    DATABASE_URL={{local_server}}/myshelf_sqlx cargo sqlx prepare --check -- --all-targets --all-features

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
