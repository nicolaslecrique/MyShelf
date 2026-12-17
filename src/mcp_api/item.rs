// The item tools: their parameter and result types, the `#[tool]` methods that
// call the core, and the router they generate (`Self::item_router()`, merged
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
use crate::core::items;

use super::MyShelf;
use super::utils::{Metadata, tool_error};

/// The parameters of `create_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateItem {
    /// The id of the shelf the item belongs to (see `list_shelves`).
    shelf_id: Uuid,
    /// Short human-readable name of the item, e.g. "Love Actually".
    title: String,
    /// The item's data, an object following the shelf's `json_schema`, e.g.
    /// `{"title": "Love Actually", "watched": true, "category": "romcom"}`.
    json_content: Map<String, Value>,
}

/// The parameters of `update_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateItem {
    /// The item's id.
    id: Uuid,
    /// The new title. Leave out to keep the current one.
    title: Option<String>,
    /// The new content, replacing the whole current one. Leave out to keep the
    /// current one.
    json_content: Option<Map<String, Value>>,
}

/// The parameters of the tools acting on one item by its id.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ItemId {
    /// The item's id.
    id: Uuid,
}

/// The parameters of `get_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GetItem {
    /// The id of the shelf the item belongs to.
    shelf_id: Uuid,
    /// The item's id.
    id: Uuid,
}

/// The parameters of `search_items`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SearchItems {
    /// The id of the shelf to search in.
    shelf_id: Uuid,
    /// What to look for in the items' titles (case-insensitive substring).
    search_query: String,
    /// Maximum number of results. Leave out for a default limit.
    max_results: Option<u32>,
    /// Whether to include each item's `json_content` in the results. Leave out
    /// to get titles only (faster, less data).
    with_content: Option<bool>,
}

/// The parameters of `list_archived_items`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListArchivedItems {
    /// The id of the shelf whose archived items to list.
    shelf_id: Uuid,
}

/// An item.
#[derive(Serialize, JsonSchema)]
struct Item {
    /// The item's id, which the other item tools take.
    id: Uuid,
    /// The id of the shelf the item belongs to.
    shelf_id: Uuid,
    title: String,
    /// The item's data, following the shelf's `json_schema`.
    json_content: Map<String, Value>,
    metadata: Metadata,
}

/// An item without its content (see `search_items` with `with_content` false,
/// and `list_archived_items`).
#[derive(Serialize, JsonSchema)]
struct ItemSummary {
    /// The item's id, which the other item tools take.
    id: Uuid,
    title: String,
    metadata: Metadata,
}

/// A list of items. (A JSON object, not a bare array: MCP clients may only
/// accept objects as structured results.)
#[derive(Serialize, JsonSchema)]
struct ItemList {
    items: Vec<ItemSummary>,
}

/// Search results: full items, content included or not.
#[derive(Serialize, JsonSchema)]
struct ItemSearchList {
    items: Vec<Item>,
}

// Each module's tools get their own `#[tool_router]`, generating a router
// function (`Self::item_router()`) that `mod.rs` merges with the others.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router(router = item_router, vis = "pub(crate)")]
// Clippy pedantic warns when an argument is taken by value but only read
// (`user`). The macros need tools to take it by value, so we silence the
// warning for the whole block. (On a tool itself, an attribute must go above
// its `///` comment: rmcp drops the description if another attribute comes
// after it.)
#[allow(clippy::needless_pass_by_value)]
impl MyShelf {
    /// Create an item in a shelf: one record following the shelf's
    /// `json_schema`, e.g. a movie in "Movies". The `json_content` must
    /// validate against the shelf's schema. Returns the new item.
    #[tool]
    async fn create_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<CreateItem>,
    ) -> Result<Json<Item>, String> {
        let new = items::NewItem {
            shelf_id: params.shelf_id,
            title: params.title,
            json_content: params.json_content,
        };
        let item = self
            .core
            .create_item(&user, new)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Change an item's title and/or content (`json_content`). Give only what
    /// changes: the rest is kept. Archived items can't be changed. Returns the
    /// updated item.
    #[tool]
    async fn update_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<UpdateItem>,
    ) -> Result<Json<Item>, String> {
        let changes = items::ItemChanges {
            title: params.title,
            json_content: params.json_content,
        };
        let item = self
            .core
            .update_item(&user, params.id, changes)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Archive an item: it leaves search results and becomes read-only. Nothing
    /// is deleted: `unarchive_item` restores it.
    #[tool]
    async fn archive_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ItemId>,
    ) -> Result<Json<ItemSummary>, String> {
        let item = self
            .core
            .archive_item(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Unarchive an item (see `list_archived_items`): it is back in search
    /// results and can be changed again.
    #[tool]
    async fn unarchive_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ItemId>,
    ) -> Result<Json<ItemSummary>, String> {
        let item = self
            .core
            .unarchive_item(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Search the active items of a shelf by title (case-insensitive
    /// substring). Returns matching items, oldest first. Set `with_content`
    /// to include each item's `json_content`; leave it out for titles only.
    #[tool]
    async fn search_items(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<SearchItems>,
    ) -> Result<Json<ItemSearchList>, String> {
        let search = items::ItemSearch {
            shelf_id: params.shelf_id,
            search_query: params.search_query,
            max_results: params.max_results,
            with_content: params.with_content.unwrap_or(false),
        };
        let results = self
            .core
            .search_items(&user, search)
            .await
            .map_err(tool_error)?;
        Ok(Json(ItemSearchList {
            items: results.items.into_iter().map(Item::from).collect(),
        }))
    }

    /// List the archived items of a shelf, oldest first, without their content.
    #[tool]
    async fn list_archived_items(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ListArchivedItems>,
    ) -> Result<Json<ItemList>, String> {
        let list = self
            .core
            .list_archived_items(&user, params.shelf_id)
            .await
            .map_err(tool_error)?;
        Ok(Json(ItemList {
            items: list.into_iter().map(ItemSummary::from).collect(),
        }))
    }

    /// Get an item, with all its data (`json_content`). Works on archived items
    /// too.
    #[tool]
    async fn get_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<GetItem>,
    ) -> Result<Json<Item>, String> {
        let item = self
            .core
            .get_item(&user, params.shelf_id, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }
}

impl From<items::Item> for Item {
    fn from(item: items::Item) -> Self {
        Self {
            id: item.id,
            shelf_id: item.shelf_id,
            title: item.title,
            json_content: item.json_content,
            metadata: item.metadata.into(),
        }
    }
}

impl From<items::ItemSummary> for ItemSummary {
    fn from(item: items::ItemSummary) -> Self {
        Self {
            id: item.id,
            title: item.title,
            metadata: item.metadata.into(),
        }
    }
}
