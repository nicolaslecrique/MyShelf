// Items: individual records in a shelf, e.g. "Love Actually" in "Movies".
// Each item follows the JSON Schema of its shelf.
//
// STUBS ONLY: the business logic is not implemented yet. The methods below
// return an error so the MCP tools compile and can be wired up; the real
// logic (validation against the shelf's schema, storage) comes next.
//
// The stubs are `async` to match the signatures the MCP tools call, but have
// no `.await` yet: silence the pedantic lint for the whole module.
#![allow(clippy::unused_async)]

use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{Core, Error};
use crate::auth::AuthUser;

/// An item.
pub struct Item {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub title: String,
    /// The item's data, following the shelf's JSON Schema.
    pub json_content: Map<String, Value>,
    pub metadata: Metadata,
}

/// An item without its content: what lists show.
pub struct ItemSummary {
    pub id: Uuid,
    pub title: String,
    pub metadata: Metadata,
}

/// What the app records about an item, besides what the user set.
// Clippy pedantic dislikes fields sharing a suffix (`_at`): it is the usual
// one for timestamps.
#[allow(clippy::struct_field_names)]
pub struct Metadata {
    pub created_at: OffsetDateTime,
    /// When the title or content last changed.
    pub updated_at: OffsetDateTime,
    /// When the item was archived, `None` while it is active.
    pub archived_at: Option<OffsetDateTime>,
}

/// An item to create.
pub struct NewItem {
    pub shelf_id: Uuid,
    pub title: String,
    pub json_content: Map<String, Value>,
}

/// Changes to an item: what is `None` stays as it is.
pub struct ItemChanges {
    pub title: Option<String>,
    pub json_content: Option<Map<String, Value>>,
}

/// How to search items of a shelf.
pub struct ItemSearch {
    pub shelf_id: Uuid,
    pub search_query: String,
    pub max_results: Option<u32>,
    pub with_content: bool,
}

/// One page of search results.
pub struct ItemSearchResults {
    pub items: Vec<Item>,
}

impl Core {
    /// Creates an item in one of the user's shelves.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived`, `Invalid` or `Storage`.
    pub async fn create_item(&self, _user: &AuthUser, _new: NewItem) -> Result<Item, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// Changes the title and/or content of one of the user's items.
    ///
    /// # Errors
    /// `ItemNotFound`, `ShelfArchived`, `Invalid` or `Storage`.
    pub async fn update_item(
        &self,
        _user: &AuthUser,
        _id: Uuid,
        _changes: ItemChanges,
    ) -> Result<Item, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// Archives one of the user's items: it leaves search results and becomes
    /// read-only, until unarchived.
    ///
    /// # Errors
    /// `ItemNotFound` or `Storage`.
    pub async fn archive_item(&self, _user: &AuthUser, _id: Uuid) -> Result<ItemSummary, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// Unarchives one of the user's items.
    ///
    /// # Errors
    /// `ItemNotFound` or `Storage`.
    pub async fn unarchive_item(&self, _user: &AuthUser, _id: Uuid) -> Result<ItemSummary, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// Searches the active items of one of the user's shelves, by title.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived` or `Storage`.
    pub async fn search_items(
        &self,
        _user: &AuthUser,
        _search: ItemSearch,
    ) -> Result<ItemSearchResults, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// The user's archived items in one of their shelves.
    ///
    /// # Errors
    /// `ShelfNotFound` or `Storage`.
    pub async fn list_archived_items(
        &self,
        _user: &AuthUser,
        _shelf_id: Uuid,
    ) -> Result<Vec<ItemSummary>, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }

    /// One of the user's items, with all its data.
    ///
    /// # Errors
    /// `ItemNotFound`, `ShelfNotFound` or `Storage`.
    pub async fn get_item(
        &self,
        _user: &AuthUser,
        _shelf_id: Uuid,
        _id: Uuid,
    ) -> Result<Item, Error> {
        Err(Error::Invalid(
            "Item management is not yet available.".to_string(),
        ))
    }
}
