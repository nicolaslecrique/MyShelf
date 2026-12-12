# MyShelf

## Run locally

Needs Rust, Docker and `scripts/setup-dev.sh` (once).

```sh
cp myshelf.example.toml myshelf.toml   # once; works as is for a local run
just db                                # starts PostgreSQL (compose.yaml)
just run                               # MCP server on http://127.0.0.1:3000/mcp
```

`just` runs the quick checks (format, lint, tests), `just full-check` everything
CI runs. The tests use the PostgreSQL of `just db` (and start it): each test
gets an empty database of its own in it, deleted once the test passes.
Outside `just` (e.g. from an IDE), they need
`DATABASE_URL=postgres://myshelf:myshelf@127.0.0.1:5432/postgres`.

## Deploy your own (Scaleway Serverless Containers)

CI publishes a public image to `ghcr.io/nicolaslecrique/myshelf`, tagged with
the commit sha, on every green push to `main`. Deploying needs only Terraform
(or OpenTofu) 1.10+, `just`, and a Scaleway API key
(`export SCW_ACCESS_KEY=... SCW_SECRET_KEY=...`). Besides the container, the
deployment creates the database and an IAM application for the container to
log in to it (see [Database](#database)), so the key needs IAM rights too
(e.g. `IAMManager` on the organization, next to the project's rights).

Terraform state is kept in a Scaleway Object Storage bucket, not on your
machine, so any checkout (or CI job) with the key deploys against the same
state. Once, create that bucket in the Scaleway console: Object Storage, region
`fr-par`, any free name, **versioning enabled** (lets you restore an earlier
state). Then:

```sh
cp infra/scaleway/backend.tfbackend.example infra/scaleway/backend.tfbackend    # set bucket
cp infra/scaleway/terraform.tfvars.example infra/scaleway/terraform.tfvars      # set project_id
just tf-init   # once per checkout
just deploy    # deploys the image built for the current commit (HEAD)
```

Without the two files (e.g. in CI), pass the same values directly:
`TF_VAR_project_id=... just tf init -backend-config=bucket=...`.

`just deploy` prints `mcp_url`, the MCP endpoint. It needs login: set
`auth_issuer`, `auth_jwks_uri` and `auth_resource` first, see [Login](#login).

### Deploy from GitHub Actions

The **Deploy** workflow is manual only: Actions > Deploy > Run workflow, then
enter the commit sha of the image to deploy (leave it empty to deploy the head
of the branch picked in "Use workflow from"). It checks the image exists on
ghcr.io before running `terraform apply`. Once, in Settings > Environments,
create a `production` environment with:

- secrets `SCW_ACCESS_KEY` and `SCW_SECRET_KEY`
- variables `SCW_PROJECT_ID`, `TF_STATE_BUCKET`, `AUTH_ISSUER`,
  `AUTH_JWKS_URI` and `AUTH_RESOURCE` (see [Login](#login))
- optionally, required reviewers, so every run waits for an approval

## Login

MyShelf serves MCP at `/mcp`, for logged-in users only. Login must be
configured: the server doesn't start without it.

Login follows the MCP authorization spec (OAuth 2.1), which Claude, ChatGPT, Le
Chat and Gemini all implement. MyShelf never handles passwords: an identity
provider logs users in and gives the AI app an access token, which MyShelf only
checks. A request to `/mcp` without a token gets a 401 pointing at
`/.well-known/oauth-protected-resource/mcp`, which names the provider; that is
how apps find where to log in.

The code is not tied to a provider. Any OAuth / OpenID Connect provider works if
it:

- issues **JWT** access tokens (not opaque ones), signed with an asymmetric key
  (RS256, ES256...) whose id is in the token header (`kid`),
- puts the `/mcp` URL in the tokens' audience (`aud`), from the `resource`
  parameter the apps send (RFC 8707 resource indicators),
- lets AI apps register themselves: Dynamic Client Registration and/or Client
  ID Metadata Documents, with Authorization Code + PKCE,
- publishes its metadata at `<issuer>/.well-known/oauth-authorization-server`
  or `<issuer>/.well-known/openid-configuration`: AI apps read it to find where
  to log in. Its `jwks_uri` field is where the signing keys are, which MyShelf
  is configured with.

Users are identified by their provider (issuer) and their id there (`sub`):
switching provider, or changing the issuer URL, gives every user a new identity.
Pick the final issuer URL (e.g. a custom domain) before having users.

Configuration: `[auth]` in `myshelf.toml` (see `myshelf.example.toml`) or the
`MYSHELF_AUTH__*` env vars; on Scaleway, the `auth_issuer`, `auth_jwks_uri` and
`auth_resource` Terraform variables. The provider is only contacted when a token is checked,
so the server starts even with placeholder values.

### With WorkOS AuthKit

1. Deploy once to get `mcp_url`, with placeholders, since it isn't known yet:
   `auth_issuer = "https://auth.example.com"`,
   `auth_jwks_uri = "https://auth.example.com/oauth2/jwks"` and
   `auth_resource = "https://placeholder.example.com/mcp"`. `/mcp` refuses
   every token until step 3.
2. In the WorkOS dashboard:
   - enable **Dynamic Client Registration** and **Client ID Metadata
     Document** (AuthKit's MCP settings), so AI apps can register themselves,
   - add `mcp_url` as a **resource indicator** and make it the default. Without
     it, tokens carry an environment-wide audience and MyShelf refuses them,
   - optionally set a custom auth domain (do it before having users, see
     above), and choose the sign-in methods.
3. Set `auth_issuer` (your AuthKit domain, e.g. `https://<name>.authkit.app`),
   `auth_jwks_uri` (that domain + `/oauth2/jwks`) and `auth_resource`
   (`mcp_url`) in `terraform.tfvars`, or as the `AUTH_ISSUER` /
   `AUTH_JWKS_URI` / `AUTH_RESOURCE` variables of the GitHub `production`
   environment, then deploy again.
4. Check: `curl -i -X POST <mcp_url>` answers 401 with a `WWW-Authenticate`
   header, and `<origin>/.well-known/oauth-protected-resource/mcp` names your
   AuthKit domain.

Then add `mcp_url` as a custom connector (or app) in Claude, ChatGPT, Le Chat
or Gemini, on the web or desktop app: it asks the user to log in once, then
works on the mobile apps too.

## Database

PostgreSQL 18 (its `uuidv7()` generates the ids), through
[sqlx](https://github.com/launchbadge/sqlx). Everywhere the same major version:
`compose.yaml` (local), the tests, CI and the Scaleway deployment.

- **Schema**: `migrations/`, applied at startup by the server itself (they are
  embedded in the binary), so a deployment brings its own schema. Add one with
  `sqlx migrate add <name>`; never edit an applied one.
- **Queries** are checked at compile time against the schema, using the query
  descriptions committed in `.sqlx/`: building never needs a database. After
  changing a query or a migration, run `just sqlx-prepare` (regenerates `.sqlx/`
  against a throwaway database, `myshelf_sqlx`, on the local server) and commit
  the result. CI fails if `.sqlx/` is out of date.
- **Tables**: `users` (a MyShelf account) and `user_identities` (the provider
  accounts that log in as a user, unique by issuer and `sub`). A user is
  created by their first tool call, not at login: MyShelf never sees logins,
  only tokens. `shelves` (title, description, the JSON Schema of their items;
  not encrypted yet) and `user_shelves` (which user owns which shelf).
- **Configuration**: `[database]` in `myshelf.toml` or `MYSHELF_DATABASE__URL`
  (see `myshelf.example.toml`). The server doesn't start if it can't reach
  the database.

On Scaleway it is a **Serverless SQL Database**, the cheapest option: it scales
to zero when idle and is then billed for storage only (Managed Databases bill
an always-on instance). Waking up adds a few seconds to the first request. To
keep it asleep, `/health` (the container's liveness probe) doesn't touch it.
It differs from plain PostgreSQL in a few ways (Scaleway's "known differences"
page), notably `pg_advisory_lock`, which sqlx uses to keep two servers from
migrating at once, is not guaranteed: harmless while the container runs one
instance (`max_scale = 1`), to revisit before raising it.

The container logs in as an IAM application, with an API key as password and
read/write access to the project's Serverless SQL Databases; Terraform creates
both and passes the connection URL as a secret environment variable. Like the
key itself, it is stored in the Terraform state (in your state bucket).

## Logs

The server logs to stdout, one JSON object per line: one at startup, one per
HTTP request (method, path, status, duration) and one at shutdown. Pipe through
`jq` to read them locally (`just run | jq`). `log_filter` (`MYSHELF_LOG_FILTER`, see
`myshelf.example.toml`) picks levels, e.g. `debug,rmcp=warn`.

On Scaleway, Cockpit collects stdout: query the container's logs from
Cockpit's Grafana (Explore), adding `| json` to filter on fields, e.g.
`| json | status >= 500`. Logs kept for the default 7 days are free.

## Architecture

| File | Role |
|---|---|
| `src/lib.rs` | Wires the app: HTTP routes, `/mcp` behind login, request logs |
| `src/main.rs` | The program: loads the config, listens, graceful shutdown |
| `src/config.rs` | Configuration (defaults, `myshelf.toml`, `MYSHELF_*` env vars) |
| `src/auth.rs` | Checks OAuth access tokens and serves the protected resource metadata |
| `src/core/` | The business logic (shelf rules...): the methods of `Core`, called by the MCP tools |
| `src/core/db/` | The database: the only module that writes SQL, private to `core` |
| `src/mcp_api.rs` | The MCP tools: translate between MCP and `Core` |
| `src/logging.rs` | JSON logs to stdout |
| `migrations/` | The database schema, applied at startup |

**Rule: `auth.rs` does not depend on the rest of the app.** It never imports
from `crate::` (no `Config`, no `MyShelf`) and has no built-in values (URLs,
durations, names): everything comes from `AuthSettings`, which `lib.rs` builds
from the config. Only external crates (axum, rmcp, jsonwebtoken, reqwest...)
are allowed, so it could be moved to its own crate and used by another app.
Nothing checks this automatically yet: keep it in mind when changing it.

**Rule: interfaces only go through `Core`.** The MCP tools (and later the REST
API) hold a `Core` and call its methods; they keep only what is specific to
their protocol (parameter and result types, error messages). The compiler
enforces that they can't reach the database: `db` is a private module of
`core`. Likewise `core` never names sqlx: database failures reach it as
`db::Error`.
