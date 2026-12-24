// Items: individual records in a shelf, e.g. "Love Actually" in "Movies".
// Each item follows the JSON Schema of its shelf.
//
// The rules:
// - an item has a name (several items may share one: the id tells them
//   apart) and a content following its shelf's JSON Schema,
// - an archived item is read-only, and out of search results,
// - items can only be created or changed while their shelf is active.
//
// AI apps send several requests at once: each change is a single statement,
// so that two at once can't undo each other's changes, or change an item just
// archived (or in a shelf just archived).

use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use super::db::{ItemFieldChanges, ItemFields, ItemRow, ItemSummaryRow};
use super::schema::Schema;
use super::{Core, Error, Page, PageRequest, check_name, check_page_limit, page_of};
use crate::auth::AuthUser;

/// Largest content, in bytes of (compact) JSON (specs.md, "Storage").
const MAX_JSON_CONTENT_BYTES: usize = 1024 * 1024;

/// An item.
pub struct Item {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub name: String,
    /// The item's data, following the shelf's JSON Schema.
    pub json_content: Map<String, Value>,
    pub metadata: Metadata,
}

/// An item without its content: what lists show.
pub struct ItemSummary {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub name: String,
    pub metadata: Metadata,
}

/// What the app records about an item, besides what the user set.
// Clippy pedantic dislikes fields sharing a suffix (`_at`): it is the usual
// one for timestamps.
#[allow(clippy::struct_field_names)]
pub struct Metadata {
    pub created_at: OffsetDateTime,
    /// When the name or content last changed.
    pub updated_at: OffsetDateTime,
    /// When the item was archived, `None` while it is active.
    pub archived_at: Option<OffsetDateTime>,
}

/// An item to create.
pub struct NewItem {
    pub shelf_id: Uuid,
    pub name: String,
    pub json_content: Map<String, Value>,
}

/// Changes to an item: what is `None` stays as it is.
pub struct ItemChanges {
    pub name: Option<String>,
    pub json_content: Option<Map<String, Value>>,
}

/// How to search items of a shelf.
pub struct ItemSearch {
    pub shelf_id: Uuid,
    /// What to look for in the items' names. `None` lists every active item
    /// of the shelf.
    pub search_query: Option<String>,
    pub page: PageRequest,
    pub with_content: bool,
}

impl Core {
    /// Creates an item in one of the user's active shelves. The content must
    /// follow the shelf's JSON Schema.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived` or `Invalid` if the item can't be
    /// created, `Storage` if the database fails.
    pub async fn create_item(&self, user: &AuthUser, new: NewItem) -> Result<Item, Error> {
        let name = check_name(&new.name)?;
        let user_id = self.get_or_create_user(user).await?;
        // The content is checked against the shelf's schema, so the shelf is
        // read first; the insert below re-checks that it is active.
        let shelf_row = self
            .db
            .find_shelf(user_id, new.shelf_id)
            .await?
            .ok_or(Error::ShelfNotFound(new.shelf_id))?;
        let schema = Schema::from_stored(shelf_row.json_schema)?;
        let json_content = check_content(&schema, new.json_content)?;

        let fields = ItemFields {
            shelf_id: new.shelf_id,
            name,
            json_content: &json_content,
        };
        if let Some(row) = self.db.insert_item(user_id, &fields).await? {
            return item(row);
        }
        // No active shelf with this id: say whether it is archived or missing.
        // (If it was unarchived in between, it was archived when the insert
        // ran.)
        match self.db.find_shelf(user_id, new.shelf_id).await? {
            Some(_) => Err(Error::ShelfArchived(new.shelf_id)),
            None => Err(Error::ShelfNotFound(new.shelf_id)),
        }
    }

    /// Changes the name and/or content of one of the user's items. A new
    /// content must follow the JSON Schema of the item's shelf.
    ///
    /// # Errors
    /// `ItemNotFound`, `ItemArchived`, `ShelfArchived` or `Invalid` if the
    /// change can't be made, `Storage` if the database fails.
    pub async fn update_item(
        &self,
        user: &AuthUser,
        id: Uuid,
        changes: ItemChanges,
    ) -> Result<Item, Error> {
        let ItemChanges { name, json_content } = changes;
        if name.is_none() && json_content.is_none() {
            return Err(Error::Invalid(
                "Nothing to change: give a new name or json_content.".to_string(),
            ));
        }
        let name = name.as_deref().map(check_name).transpose()?;
        let user_id = self.get_or_create_user(user).await?;
        // A new content is checked against the schema of the item's shelf, so
        // the item is read first (which also proves it is the user's); the
        // update below re-checks that the item and its shelf are active.
        let found = self
            .db
            .find_item(user_id, id)
            .await?
            .ok_or(Error::ItemNotFound(id))?;
        let json_content = match json_content {
            Some(content) => {
                let shelf_row = self
                    .db
                    .find_shelf(user_id, found.shelf_id)
                    .await?
                    .ok_or(Error::ShelfNotFound(found.shelf_id))?;
                let schema = Schema::from_stored(shelf_row.json_schema)?;
                Some(check_content(&schema, content)?)
            }
            None => None,
        };

        let changes = ItemFieldChanges {
            name,
            json_content: json_content.as_deref(),
        };
        if let Some(row) = self.db.update_active_item(user_id, id, &changes).await? {
            return item(row);
        }
        // No active item with this id: say whether it is archived, in an
        // archived shelf, or missing. (If it changed in between, it was in
        // that state when the update ran.)
        match self.db.find_item(user_id, id).await? {
            None => Err(Error::ItemNotFound(id)),
            Some(row) if row.archived_at.is_some() => Err(Error::ItemArchived(id)),
            Some(row) => Err(Error::ShelfArchived(row.shelf_id)),
        }
    }

    /// Archives one of the user's items: it leaves search results and becomes
    /// read-only, until unarchived. Archiving an archived item does nothing
    /// (e.g. when a call is retried).
    ///
    /// # Errors
    /// `ItemNotFound` if the user has no such item, `Storage` if the database
    /// fails.
    pub async fn archive_item(&self, user: &AuthUser, id: Uuid) -> Result<ItemSummary, Error> {
        self.set_item_archived(user, id, true).await
    }

    /// Unarchives one of the user's items. Unarchiving an active item does
    /// nothing.
    ///
    /// # Errors
    /// `ItemNotFound` if the user has no such item, `Storage` if the database
    /// fails.
    pub async fn unarchive_item(&self, user: &AuthUser, id: Uuid) -> Result<ItemSummary, Error> {
        self.set_item_archived(user, id, false).await
    }

    async fn set_item_archived(
        &self,
        user: &AuthUser,
        id: Uuid,
        archived: bool,
    ) -> Result<ItemSummary, Error> {
        let user_id = self.get_or_create_user(user).await?;
        let row = self
            .db
            .set_item_archived(user_id, id, archived)
            .await?
            .ok_or(Error::ItemNotFound(id))?;
        Ok(summary(row))
    }

    /// Searches the active items of one of the user's active shelves, oldest
    /// first: by name (case-insensitive substring) when `search_query` is
    /// given, every active item when it is `None`. Returns one page;
    /// `next_cursor` gives the following one. Without `with_content`, the
    /// content is not read from the database and each result's
    /// `json_content` is empty.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived`, `Invalid` (a `limit` out of range)
    /// or `Storage` if the database fails.
    pub async fn search_items(
        &self,
        user: &AuthUser,
        search: ItemSearch,
    ) -> Result<Page<Item>, Error> {
        let limit = check_page_limit(search.page.limit)?;
        let user_id = self.get_or_create_user(user).await?;
        // The shelf must be the user's and active. This is a read: if the
        // shelf is archived right after this check, the search still runs on
        // it once, and its items stay readable through `get_item` anyway.
        let shelf_row = self
            .db
            .find_shelf(user_id, search.shelf_id)
            .await?
            .ok_or(Error::ShelfNotFound(search.shelf_id))?;
        if shelf_row.archived_at.is_some() {
            return Err(Error::ShelfArchived(search.shelf_id));
        }

        // One extra row is read, to know whether a next page exists.
        let rows = if search.with_content {
            self.db
                .search_items(
                    user_id,
                    search.shelf_id,
                    search.search_query.as_deref(),
                    search.page.cursor,
                    i64::from(limit) + 1,
                )
                .await?
                .into_iter()
                .map(item)
                .collect::<Result<Vec<_>, _>>()?
        } else {
            self.db
                .search_item_summaries(
                    user_id,
                    search.shelf_id,
                    search.search_query.as_deref(),
                    search.page.cursor,
                    i64::from(limit) + 1,
                )
                .await?
                .into_iter()
                .map(item_without_content)
                .collect()
        };
        Ok(page_of(rows, limit, |item: &Item| item.id))
    }

    /// The user's archived items in one of their shelves, oldest first,
    /// without their content, one page at a time. The shelf may be archived
    /// itself: its archived items stay listed.
    ///
    /// # Errors
    /// `ShelfNotFound` if the user has no such shelf, `Invalid` (a `limit`
    /// out of range) or `Storage` if the database fails.
    pub async fn list_archived_items(
        &self,
        user: &AuthUser,
        shelf_id: Uuid,
        page: PageRequest,
    ) -> Result<Page<ItemSummary>, Error> {
        let limit = check_page_limit(page.limit)?;
        let user_id = self.get_or_create_user(user).await?;
        // The shelf must be the user's (archived or not).
        self.db
            .find_shelf(user_id, shelf_id)
            .await?
            .ok_or(Error::ShelfNotFound(shelf_id))?;
        // One extra row is read, to know whether a next page exists.
        let rows = self
            .db
            .list_archived_items(user_id, shelf_id, page.cursor, i64::from(limit) + 1)
            .await?;
        Ok(page_of(
            rows.into_iter().map(summary).collect(),
            limit,
            |item: &ItemSummary| item.id,
        ))
    }

    /// One of the user's items, with all its data, archived or not.
    ///
    /// # Errors
    /// `ItemNotFound` if the user has no such item, `Storage` if the database
    /// fails.
    pub async fn get_item(&self, user: &AuthUser, id: Uuid) -> Result<Item, Error> {
        let user_id = self.get_or_create_user(user).await?;
        let row = self
            .db
            .find_item(user_id, id)
            .await?
            .ok_or(Error::ItemNotFound(id))?;
        item(row)
    }
}

/// The content, checked against the shelf's schema, as compact JSON text,
/// ready to store.
fn check_content(schema: &Schema, content: Map<String, Value>) -> Result<String, Error> {
    let instance = Value::Object(content);
    let json = instance.to_string();
    if json.len() > MAX_JSON_CONTENT_BYTES {
        return Err(Error::Invalid(format!(
            "The json_content is too large: {} bytes of JSON, the maximum is {MAX_JSON_CONTENT_BYTES}.",
            json.len()
        )));
    }
    schema.check_content(&instance)?;
    Ok(json)
}

fn item(row: ItemRow) -> Result<Item, Error> {
    // The app stored this JSON itself, after checking it: only the parsing can
    // fail here, if the database returns something else than what was written.
    let json_content =
        serde_json::from_str::<Map<String, Value>>(&row.json_content).map_err(|error| {
            Error::Storage(anyhow::Error::new(error).context("reading a stored json_content"))
        })?;
    Ok(Item {
        id: row.id,
        shelf_id: row.shelf_id,
        name: row.name,
        json_content,
        metadata: Metadata {
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        },
    })
}

fn summary(row: ItemSummaryRow) -> ItemSummary {
    ItemSummary {
        id: row.id,
        shelf_id: row.shelf_id,
        name: row.name,
        metadata: Metadata {
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        },
    }
}

/// An item read without its content: `json_content` is empty.
fn item_without_content(row: ItemSummaryRow) -> Item {
    let ItemSummary {
        id,
        shelf_id,
        name,
        metadata,
    } = summary(row);
    Item {
        id,
        shelf_id,
        name,
        json_content: Map::new(),
        metadata,
    }
}
