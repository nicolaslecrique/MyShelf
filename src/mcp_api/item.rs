// The item tools' parameter and result types, and their conversions from the
// core types. Declared here (not in the core) because their doc comments are
// written for the AI: rmcp sends them as descriptions in the tools' JSON
// Schemas.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::utils::Metadata;

/// The parameters of `create_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateItem {
    /// The id of the shelf the item belongs to (see `list_shelves`).
    pub shelf_id: Uuid,
    /// Short human-readable name of the item, e.g. "Love Actually".
    pub title: String,
    /// The item's data, an object following the shelf's `json_schema`, e.g.
    /// `{"title": "Love Actually", "watched": true, "category": "romcom"}`.
    pub json_content: Map<String, Value>,
}

/// The parameters of `update_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateItem {
    /// The item's id.
    pub id: Uuid,
    /// The new title. Leave out to keep the current one.
    pub title: Option<String>,
    /// The new content, replacing the whole current one. Leave out to keep the
    /// current one.
    pub json_content: Option<Map<String, Value>>,
}

/// The parameters of the tools acting on one item by its id.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ItemId {
    /// The item's id.
    pub id: Uuid,
}

/// The parameters of `get_item`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct GetItem {
    /// The id of the shelf the item belongs to.
    pub shelf_id: Uuid,
    /// The item's id.
    pub id: Uuid,
}

/// The parameters of `search_items`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchItems {
    /// The id of the shelf to search in.
    pub shelf_id: Uuid,
    /// What to look for in the items' titles (case-insensitive substring).
    pub search_query: String,
    /// Maximum number of results. Leave out for a default limit.
    pub max_results: Option<u32>,
    /// Whether to include each item's `json_content` in the results. Leave out
    /// to get titles only (faster, less data).
    pub with_content: Option<bool>,
}

/// The parameters of `list_archived_items`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListArchivedItems {
    /// The id of the shelf whose archived items to list.
    pub shelf_id: Uuid,
}

/// An item.
#[derive(Serialize, JsonSchema)]
pub(super) struct Item {
    /// The item's id, which the other item tools take.
    pub id: Uuid,
    /// The id of the shelf the item belongs to.
    pub shelf_id: Uuid,
    pub title: String,
    /// The item's data, following the shelf's `json_schema`.
    pub json_content: Map<String, Value>,
    pub metadata: Metadata,
}

/// An item without its content (see `search_items` with `with_content` false,
/// and `list_archived_items`).
#[derive(Serialize, JsonSchema)]
pub(super) struct ItemSummary {
    /// The item's id, which the other item tools take.
    pub id: Uuid,
    pub title: String,
    pub metadata: Metadata,
}

/// A list of items. (A JSON object, not a bare array: MCP clients may only
/// accept objects as structured results.)
#[derive(Serialize, JsonSchema)]
pub(super) struct ItemList {
    pub items: Vec<ItemSummary>,
}

/// Search results: full items, content included or not.
#[derive(Serialize, JsonSchema)]
pub(super) struct ItemSearchList {
    pub items: Vec<Item>,
}

impl From<crate::core::items::Item> for Item {
    fn from(item: crate::core::items::Item) -> Self {
        Self {
            id: item.id,
            shelf_id: item.shelf_id,
            title: item.title,
            json_content: item.json_content,
            metadata: item.metadata.into(),
        }
    }
}

impl From<crate::core::items::ItemSummary> for ItemSummary {
    fn from(item: crate::core::items::ItemSummary) -> Self {
        Self {
            id: item.id,
            title: item.title,
            metadata: item.metadata.into(),
        }
    }
}
