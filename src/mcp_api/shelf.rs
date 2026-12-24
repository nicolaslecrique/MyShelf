// The shelf tools: their parameter and result types, the `#[tool]` methods that
// call the core, and the router they generate (`Self::shelf_router()`, merged
// into the server's router in `mod.rs`).
//
// The types are declared here, not in the core, because their doc comments are
// written for the AI: rmcp sends them as descriptions in the tools' JSON
// Schemas.

use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::core::PageRequest;
use crate::core::shelves;

use super::MyShelf;
use super::utils::{Metadata, tool_error};

/// The parameters of `create_shelf`.
// `deny_unknown_fields`: a misspelled parameter is an error the AI reads,
// rather than silently ignored.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateShelf {
    /// Short name of the kind of items stored, e.g. "Movies".
    name: String,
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
    /// The new name. Leave out to keep the current one.
    name: Option<String>,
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

/// The parameters of `list_shelves` and `list_archived_shelves`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListShelves {
    /// Maximum number of shelves per call. Leave out for a default limit.
    limit: Option<u32>,
    /// The `next_cursor` of a previous call, to get the following page. Leave
    /// out to start from the oldest shelves.
    cursor: Option<Uuid>,
}

/// A shelf.
#[derive(Serialize, JsonSchema)]
struct Shelf {
    /// The shelf's id, which the other shelf tools take.
    id: Uuid,
    name: String,
    description: String,
    /// The JSON Schema every item of the shelf follows.
    json_schema: Map<String, Value>,
    metadata: Metadata,
}

/// A shelf, without its schema (see `get_shelf`).
#[derive(Serialize, JsonSchema)]
struct ShelfSummary {
    /// The shelf's id, which the other shelf tools take.
    id: Uuid,
    name: String,
    description: String,
    metadata: Metadata,
}

/// A page of shelves. (A JSON object, not a bare array: MCP clients may only
/// accept objects as structured results.)
#[derive(Serialize, JsonSchema)]
struct ShelfList {
    shelves: Vec<ShelfSummary>,
    /// Pass as `cursor` to get the next page. `null` when this is the last
    /// page.
    next_cursor: Option<Uuid>,
}

// Each module's tools get their own `#[tool_router]`, generating a router
// function (`Self::shelf_router()`) that `mod.rs` merges with the others.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router(router = shelf_router, vis = "pub(crate)")]
// Clippy pedantic warns when an argument is taken by value but only read
// (`user`). The macros need tools to take it by value, so we silence the
// warning for the whole block. (On a tool itself, an attribute must go above
// its `///` comment: rmcp drops the description if another attribute comes
// after it.)
#[allow(clippy::needless_pass_by_value)]
impl MyShelf {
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
            name: params.name,
            description: params.description,
            json_schema: params.json_schema,
        };
        let shelf = self
            .core
            .create_shelf(&user, new)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Change a shelf's name, description and/or item schema (`json_schema`).
    /// Give only what changes: the rest is kept. Archived shelves can't be
    /// changed. Returns the updated shelf.
    #[tool]
    async fn update_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<UpdateShelf>,
    ) -> Result<Json<Shelf>, String> {
        let changes = shelves::ShelfChanges {
            name: params.name,
            description: params.description,
            json_schema: params.json_schema,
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
    /// included (see `list_archived_shelves`). Returns one page per call: keep
    /// calling with `next_cursor` as `cursor` until it is `null` to see every
    /// shelf.
    #[tool]
    async fn list_shelves(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ListShelves>,
    ) -> Result<Json<ShelfList>, String> {
        self.list(&user, false, params).await
    }

    /// List the user's archived shelves, oldest first, without their schemas.
    /// Returns one page per call: keep calling with `next_cursor` as `cursor`
    /// until it is `null` to see every shelf.
    #[tool]
    async fn list_archived_shelves(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ListShelves>,
    ) -> Result<Json<ShelfList>, String> {
        self.list(&user, true, params).await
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

    async fn list(
        &self,
        user: &AuthUser,
        archived: bool,
        params: ListShelves,
    ) -> Result<Json<ShelfList>, String> {
        let page = self
            .core
            .list_shelves(
                user,
                archived,
                PageRequest {
                    limit: params.limit,
                    cursor: params.cursor,
                },
            )
            .await
            .map_err(tool_error)?;
        Ok(Json(ShelfList {
            shelves: page.items.into_iter().map(ShelfSummary::from).collect(),
            next_cursor: page.next_cursor,
        }))
    }
}

impl From<shelves::Shelf> for Shelf {
    fn from(shelf: shelves::Shelf) -> Self {
        Self {
            id: shelf.id,
            name: shelf.name,
            description: shelf.description,
            json_schema: shelf.json_schema.into_map(),
            metadata: shelf.metadata.into(),
        }
    }
}

impl From<shelves::ShelfSummary> for ShelfSummary {
    fn from(shelf: shelves::ShelfSummary) -> Self {
        Self {
            id: shelf.id,
            name: shelf.name,
            description: shelf.description,
            metadata: shelf.metadata.into(),
        }
    }
}
