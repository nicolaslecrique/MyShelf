// The MyShelf MCP server: the type that holds our tools and its tool router.
//
// Tools only translate between MCP and the core (`core/`, the business
// logic): they take the parameters the AI sends, call the core, and turn its
// answer into what the AI reads. Their parameter and result types are
// declared here, not in the core, because their doc comments are written for
// the AI: rmcp sends them as descriptions in the tools' JSON Schemas.

// `tool` and `tool_router` are *macros* (code that writes code at compile time).
// They save us from hand-writing the MCP plumbing (tool listing, JSON schemas,
// request dispatch).
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::core::{Core, shelves};

// `#[derive(Clone)]` auto-generates a `.clone()` method. The MCP service creates a
// fresh server handler per request (see the closure in `mcp_service`, `lib.rs`), and the macros
// require the type to be cloneable.
#[derive(Clone)]
// This is the type that *is* our MCP server; its `#[tool]` methods become MCP tools.
pub struct MyShelf {
    core: Core,
}

/// The parameters of `create_shelf`.
// `deny_unknown_fields`: a misspelled parameter is an error the AI reads,
// rather than silently ignored.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateShelf {
    /// Short name of the kind of items stored, e.g. "Movies". Unique among the
    /// user's active shelves.
    title: String,
    /// What the shelf holds and what it is for, e.g. "Movies I watched or want
    /// to watch". Helps pick the right shelf later.
    description: String,
    /// JSON Schema of one item: an object whose properties are the information
    /// stored about each item, e.g. `{"type": "object", "properties": {"title":
    /// {"type": "string"}, "watched": {"type": "boolean"}}, "required":
    /// ["title"]}`. References (`$ref`) must stay inside the schema.
    json_schema: Map<String, Value>,
}

/// The parameters of `update_shelf`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateShelf {
    /// The shelf's id.
    id: Uuid,
    /// The new title. Leave out to keep the current one.
    title: Option<String>,
    /// The new description. Leave out to keep the current one.
    description: Option<String>,
    /// The new JSON Schema of one item, replacing the whole current one (same
    /// rules as in `create_shelf`). Leave out to keep the current one.
    json_schema: Option<Map<String, Value>>,
}

/// The parameters of the tools acting on one shelf.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ShelfId {
    /// The shelf's id.
    id: Uuid,
}

/// A shelf.
#[derive(Serialize, JsonSchema)]
struct Shelf {
    /// The shelf's id, which the other shelf tools take.
    id: Uuid,
    title: String,
    description: String,
    /// The JSON Schema every item of the shelf follows.
    json_schema: Value,
    metadata: Metadata,
}

/// A shelf, without its schema (see `get_shelf`).
#[derive(Serialize, JsonSchema)]
struct ShelfSummary {
    /// The shelf's id, which the other shelf tools take.
    id: Uuid,
    title: String,
    description: String,
    metadata: Metadata,
}

/// What `MyShelf` records about a shelf. Times are RFC 3339, in UTC.
#[derive(Serialize, JsonSchema)]
// Clippy pedantic dislikes fields sharing a suffix (`_at`): these names are
// what the AI reads, and the usual ones for timestamps.
#[allow(clippy::struct_field_names)]
struct Metadata {
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(schema_with = "date_time")]
    created_at: OffsetDateTime,
    /// When the title, description or schema last changed.
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(schema_with = "date_time")]
    updated_at: OffsetDateTime,
    /// When the shelf was archived; null while it is active.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schemars(schema_with = "optional_date_time")]
    archived_at: Option<OffsetDateTime>,
}

// The JSON Schemas of times, which schemars can't derive for `time`'s types.

fn date_time(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": "string", "format": "date-time" })
}

fn optional_date_time(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": ["string", "null"], "format": "date-time" })
}

/// A list of shelves. (A JSON object, not a bare array: MCP clients may only
/// accept objects as structured results.)
#[derive(Serialize, JsonSchema)]
struct ShelfList {
    shelves: Vec<ShelfSummary>,
}

// `#[tool_router]` is applied to an `impl` block (where methods are defined). It
// scans the methods marked `#[tool]` and generates a router mapping tool names to
// methods.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router]
// Clippy pedantic warns when an argument is taken by value but only read
// (`user`). The macros need tools to take it by value, so we silence the
// warning for the whole block. (On a tool itself, an attribute must go above
// its `///` comment: rmcp drops the description if another attribute comes
// after it.)
#[allow(clippy::needless_pass_by_value)]
impl MyShelf {
    pub fn new(core: Core) -> Self {
        Self { core }
    }

    // `///` is a *doc comment*. rmcp reuses it as the tool's description, which
    // is sent to the AI client so it knows WHEN to call this tool. So write
    // these for the model, not just for humans.
    /// Greet the logged-in user, confirming `MyShelf` knows who they are.
    // Marks this method as an MCP tool. The tool name defaults to the function
    // name (`hello_me`).
    #[tool]
    // `async fn`: it waits on the database. `&self` = borrow the instance
    // read-only (no ownership taken). `user: AuthUser`: rmcp fills this
    // parameter from the request (see `FromContextPart` in `auth.rs`), it is not
    // an argument the AI sends. rmcp turns the `Result` into an MCP text
    // response: `Err` marks it as a tool error (`is_error`), which the AI reads,
    // as opposed to a protocol error.
    async fn hello_me(&self, user: AuthUser) -> Result<String, String> {
        // The first call of a new user creates their MyShelf account.
        let user_id = self.core.user_id(&user).await.map_err(tool_error)?;
        // `format!` builds an owned `String`, filling each `{}` with the next
        // argument (or the variable named inside the braces).
        Ok(format!(
            "Hello, {}! You are logged in to MyShelf as user {user_id} (identity provider: {}).",
            user.subject, user.issuer
        ))
    }

    // The shelf tools return `Json<...>`: a *structured* result, which rmcp
    // sends both as JSON (`structuredContent`) and as text, and whose JSON
    // Schema it advertises in the tool list (`outputSchema`), so that apps
    // built on MyShelf can rely on its shape. `Parameters<...>`: the arguments
    // the AI sends, whose JSON Schema rmcp advertises too.

    /// Create a shelf: a collection of items sharing the same structure, e.g.
    /// "Movies", "Books to read", "Business ideas". Before creating one, agree
    /// with the user on the information to store for each item (e.g. for a
    /// movie: title, IMDB link, watched or not): it makes the shelf's
    /// `json_schema`. Returns the new shelf.
    #[tool]
    async fn create_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<CreateShelf>,
    ) -> Result<Json<Shelf>, String> {
        let new = shelves::NewShelf {
            title: params.title,
            description: params.description,
            json_schema: Value::Object(params.json_schema),
        };
        let shelf = self
            .core
            .create_shelf(&user, new)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Change a shelf's title, description and/or item schema (`json_schema`).
    /// Give only what changes: the rest is kept. Archived shelves can't be
    /// changed. Returns the updated shelf.
    #[tool]
    async fn update_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<UpdateShelf>,
    ) -> Result<Json<Shelf>, String> {
        let changes = shelves::ShelfChanges {
            title: params.title,
            description: params.description,
            json_schema: params.json_schema.map(Value::Object),
        };
        let shelf = self
            .core
            .update_shelf(&user, params.id, changes)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Archive a shelf the user no longer uses: it leaves `list_shelves` and
    /// becomes read-only. Nothing is deleted: `unarchive_shelf` restores it.
    #[tool]
    async fn archive_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<ShelfSummary>, String> {
        let shelf = self
            .core
            .archive_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Unarchive a shelf (see `list_archived_shelves`): it is back in
    /// `list_shelves` and can be changed again.
    #[tool]
    async fn unarchive_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<ShelfSummary>, String> {
        let shelf = self
            .core
            .unarchive_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// List the user's shelves, oldest first, without their schemas. Use it to
    /// find the shelf the user is talking about. Archived shelves are not
    /// included (see `list_archived_shelves`).
    #[tool]
    async fn list_shelves(&self, user: AuthUser) -> Result<Json<ShelfList>, String> {
        self.list(&user, false).await
    }

    /// List the user's archived shelves, oldest first, without their schemas.
    #[tool]
    async fn list_archived_shelves(&self, user: AuthUser) -> Result<Json<ShelfList>, String> {
        self.list(&user, true).await
    }

    /// Get a shelf, with its `json_schema`: the structure of its items. Works on
    /// archived shelves too.
    #[tool]
    async fn get_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<Shelf>, String> {
        let shelf = self
            .core
            .get_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    async fn list(&self, user: &AuthUser, archived: bool) -> Result<Json<ShelfList>, String> {
        let list = self
            .core
            .list_shelves(user, archived)
            .await
            .map_err(tool_error)?;
        Ok(Json(ShelfList {
            shelves: list.into_iter().map(ShelfSummary::from).collect(),
        }))
    }
}

/// What a tool tells the AI when the core refuses or fails a request. Storage
/// failures are logged here: the AI only learns that storage is unavailable.
// By value: it is called as `.map_err(tool_error)`.
#[allow(clippy::needless_pass_by_value)]
fn tool_error(error: crate::core::Error) -> String {
    if let crate::core::Error::Storage(cause) = &error {
        // `{:#}`: the error and its causes, on one line.
        let error = format!("{cause:#}");
        tracing::error!(error, "database error");
    }
    error.to_string()
}

impl From<shelves::Shelf> for Shelf {
    fn from(shelf: shelves::Shelf) -> Self {
        Self {
            id: shelf.id,
            title: shelf.title,
            description: shelf.description,
            json_schema: shelf.json_schema,
            metadata: shelf.metadata.into(),
        }
    }
}

impl From<shelves::ShelfSummary> for ShelfSummary {
    fn from(shelf: shelves::ShelfSummary) -> Self {
        Self {
            id: shelf.id,
            title: shelf.title,
            description: shelf.description,
            metadata: shelf.metadata.into(),
        }
    }
}

impl From<shelves::Metadata> for Metadata {
    fn from(metadata: shelves::Metadata) -> Self {
        Self {
            created_at: metadata.created_at,
            updated_at: metadata.updated_at,
            archived_at: metadata.archived_at,
        }
    }
}

// Implements rmcp's `ServerHandler` trait, i.e. the glue that answers MCP
// requests like "list tools"/"call tool", using the router above. Without this,
// `MyShelf` would be a plain struct that MCP clients can't talk to.
// `name` is how the server introduces itself to AI apps. The version sent with
// it is the one in `Cargo.toml`.
#[tool_handler(name = "MyShelf")]
impl ServerHandler for MyShelf {}
