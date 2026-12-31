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

use base64::Engine;
use serde::{Deserialize, Serialize};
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

/// How a search orders its results. Each order is total: items sharing the
/// sort key (e.g. the same `updated_at`) are ordered by id.
#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSort {
    /// Oldest created first.
    CreatedAtAsc,
    /// Newest created first.
    CreatedAtDesc,
    /// Least recently updated first.
    UpdatedAtAsc,
    /// Most recently updated first.
    #[default]
    UpdatedAtDesc,
}

impl ItemSort {
    /// The timestamp this order sorts by: an item's `created_at` or
    /// `updated_at`.
    fn key_of(self, metadata: &Metadata) -> OffsetDateTime {
        match self {
            Self::CreatedAtAsc | Self::CreatedAtDesc => metadata.created_at,
            Self::UpdatedAtAsc | Self::UpdatedAtDesc => metadata.updated_at,
        }
    }
}

/// A search cursor, decoded: the order of the search and the position of the
/// previous page's last item in it. Clients only ever see it encoded as an
/// opaque string, which they pass back unchanged.
#[derive(Serialize, Deserialize)]
struct SearchCursor {
    /// The order the search was run with; a cursor only works with it.
    sort: ItemSort,
    /// The sort key of the page's last item (`created_at` or `updated_at`,
    /// per `sort`).
    key: OffsetDateTime,
    /// The id of the page's last item, breaking ties on `key`.
    id: Uuid,
}

/// The cursor as clients see it: URL-safe base64 of the JSON payload.
fn encode_cursor(cursor: &SearchCursor) -> String {
    // Serializing this plain data cannot fail.
    let json = serde_json::to_vec(cursor).expect("serializing a search cursor");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
}

fn decode_cursor(text: &str) -> Result<SearchCursor, Error> {
    let invalid = || {
        Error::Invalid(
            "The cursor is invalid: pass the next_cursor of a previous search_items call, unchanged."
                .to_string(),
        )
    };
    let json = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| invalid())?;
    serde_json::from_slice(&json).map_err(|_| invalid())
}

/// The checked start of a search, shared by `search_items` and
/// `search_item_summaries`: the limit, the sort, the position to start from,
/// and the user's id once the shelf is known to be theirs and active.
struct SearchStart {
    user_id: Uuid,
    limit: u32,
    sort: ItemSort,
    /// The sort key and id of the previous page's last item, to start after.
    position: Option<(OffsetDateTime, Uuid)>,
}

/// The opaque `next_cursor` of a search page, computed from its last item.
fn search_cursor(sort: ItemSort, metadata: &Metadata, id: Uuid) -> String {
    encode_cursor(&SearchCursor {
        sort,
        key: sort.key_of(metadata),
        id,
    })
}

/// How to search items of a shelf.
pub struct ItemSearch {
    pub shelf_id: Uuid,
    /// What to look for in the items' names. `None` lists every active item
    /// of the shelf.
    pub search_query: Option<String>,
    /// How to order the results.
    pub sort: ItemSort,
    /// Items per call. `None` for the default limit.
    pub limit: Option<u32>,
    /// The `next_cursor` of a previous call, as the opaque string it gave.
    /// `None` to start at the beginning of the results.
    pub cursor: Option<String>,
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
        // A new content is checked against the schema of the item's shelf,
        // read in one query with the item (which proves it is the user's). A
        // new name needs no read: the update below re-checks that the item and
        // its shelf are active, and the error path below says why not.
        let json_content = match json_content {
            Some(content) => {
                let stored = self
                    .db
                    .find_item_schema(user_id, id)
                    .await?
                    .ok_or(Error::ItemNotFound(id))?;
                let schema = Schema::from_stored(stored)?;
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

    /// Searches the active items of one of the user's active shelves, ordered
    /// by `sort`: by name (case-insensitive substring) when `search_query` is
    /// given, every active item when it is `None`. Returns one page, with each
    /// item's content; `next_cursor` gives the following one. To read the
    /// names only, use `search_item_summaries`.
    ///
    /// The cursor is opaque: it encodes the order and the position of the
    /// previous page's last item, and only works with the same `sort`. Pages
    /// are keyset-paginated on the sort key and id, so with a creation-based
    /// order, items added or archived between two calls neither skip nor
    /// repeat. With an update-based order, an item changed between two calls
    /// moves to its new position, and a page boundary can repeat or skip it.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived`, `Invalid` (a `limit` out of range,
    /// an invalid cursor, or a cursor returned for another `sort`) or
    /// `Storage` if the database fails.
    pub async fn search_items(
        &self,
        user: &AuthUser,
        search: ItemSearch,
    ) -> Result<Page<Item, String>, Error> {
        let start = self.search_start(user, &search).await?;
        // One extra row is read, to know whether a next page exists.
        let rows = self
            .db
            .search_items(
                start.user_id,
                search.shelf_id,
                search.search_query.as_deref(),
                start.sort,
                start.position,
                i64::from(start.limit) + 1,
            )
            .await?;
        // No row: the shelf may simply have no matching active item, or not be
        // one of the user's active shelves (the query reads only those).
        if rows.is_empty() {
            self.search_shelf_error(start.user_id, search.shelf_id)
                .await?;
        }
        let rows = rows.into_iter().map(item).collect::<Result<Vec<_>, _>>()?;
        Ok(page_of(rows, start.limit, |item: &Item| {
            search_cursor(start.sort, &item.metadata, item.id)
        }))
    }

    /// The same search as `search_items`, without reading the items' content:
    /// each result is a summary. The cursor rules are the same.
    ///
    /// # Errors
    /// Same as `search_items`.
    pub async fn search_item_summaries(
        &self,
        user: &AuthUser,
        search: ItemSearch,
    ) -> Result<Page<ItemSummary, String>, Error> {
        let start = self.search_start(user, &search).await?;
        // One extra row is read, to know whether a next page exists.
        let rows = self
            .db
            .search_item_summaries(
                start.user_id,
                search.shelf_id,
                search.search_query.as_deref(),
                start.sort,
                start.position,
                i64::from(start.limit) + 1,
            )
            .await?;
        // No row: the shelf may simply have no matching active item, or not be
        // one of the user's active shelves (the query reads only those).
        if rows.is_empty() {
            self.search_shelf_error(start.user_id, search.shelf_id)
                .await?;
        }
        let rows = rows.into_iter().map(summary).collect();
        Ok(page_of(rows, start.limit, |item: &ItemSummary| {
            search_cursor(start.sort, &item.metadata, item.id)
        }))
    }

    /// What both searches check and compute before reading any row. The shelf
    /// itself is checked by the search query, which reads only the user's
    /// active shelves; a search that returns no row says why, in
    /// `search_shelf_error`.
    async fn search_start(
        &self,
        user: &AuthUser,
        search: &ItemSearch,
    ) -> Result<SearchStart, Error> {
        let limit = check_page_limit(search.limit)?;
        let sort = search.sort;
        let cursor = search.cursor.as_deref().map(decode_cursor).transpose()?;
        if let Some(cursor) = &cursor
            && cursor.sort != sort
        {
            return Err(Error::Invalid(
                "The cursor was returned for a different sort: pass the same sort as the call that returned it."
                    .to_string(),
            ));
        }
        let user_id = self.get_or_create_user(user).await?;
        Ok(SearchStart {
            user_id,
            limit,
            sort,
            position: cursor.map(|cursor| (cursor.key, cursor.id)),
        })
    }

    /// What a search that returned no row knows about the shelf: either it has
    /// no matching active item (the empty page stands), or it is not one of
    /// the user's active shelves, which the search query filtered out. Reads
    /// the shelf to tell which, for the error.
    async fn search_shelf_error(&self, user_id: Uuid, shelf_id: Uuid) -> Result<(), Error> {
        match self.db.find_shelf(user_id, shelf_id).await? {
            None => Err(Error::ShelfNotFound(shelf_id)),
            Some(row) if row.archived_at.is_some() => Err(Error::ShelfArchived(shelf_id)),
            Some(_) => Ok(()),
        }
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
