// Items, and which user can use them: an item is only ever reached through
// its shelf's row in `user_shelves` (joined on `shelf_id`). That is how every
// query below keeps to the user's own items.

use time::OffsetDateTime;
use uuid::Uuid;

use super::{Db, Error};
use crate::core::items::ItemSort;

/// An item, as stored.
pub struct ItemRow {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub name: String,
    /// JSON text.
    pub json_content: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// An item without its content, as stored: what lists need.
pub struct ItemSummaryRow {
    pub id: Uuid,
    pub shelf_id: Uuid,
    pub name: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// What a user sets on an item, ready to store.
pub struct ItemFields<'a> {
    pub shelf_id: Uuid,
    pub name: &'a str,
    /// JSON text.
    pub json_content: &'a str,
}

/// Changes to what a user set on an item, ready to store: what is `None`
/// stays as it is.
pub struct ItemFieldChanges<'a> {
    pub name: Option<&'a str>,
    /// JSON text.
    pub json_content: Option<&'a str>,
}

impl Db {
    /// The user's item with this id, if they have one (archived or not).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn find_item(&self, user_id: Uuid, item_id: Uuid) -> Result<Option<ItemRow>, Error> {
        sqlx::query_as!(
            ItemRow,
            "SELECT i.id, i.shelf_id, i.name, i.json_content,
                    i.created_at, i.updated_at, i.archived_at
             FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
             WHERE us.user_id = $1 AND i.id = $2",
            user_id,
            item_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// The JSON Schema of the shelf of the user's item with this id, if they
    /// have one: what checking a new content needs, read in one query with the
    /// item itself (an item's shelf always exists: `items.shelf_id` references
    /// `shelves`).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn find_item_schema(
        &self,
        user_id: Uuid,
        item_id: Uuid,
    ) -> Result<Option<String>, Error> {
        sqlx::query_scalar!(
            "SELECT s.json_schema
             FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
             JOIN shelves s ON s.id = i.shelf_id
             WHERE us.user_id = $1 AND i.id = $2",
            user_id,
            item_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Creates an item in one of the user's shelves, if the shelf is active,
    /// and returns it, or `None` if they have no such active shelf.
    ///
    /// One statement: Postgres locks the shelf's row while it runs, so an item
    /// can't be added to a shelf just archived.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn insert_item(
        &self,
        user_id: Uuid,
        fields: &ItemFields<'_>,
    ) -> Result<Option<ItemRow>, Error> {
        sqlx::query_as!(
            ItemRow,
            r#"INSERT INTO items (shelf_id, name, json_content)
               SELECT s.id, $3, $4
               FROM shelves s JOIN user_shelves us ON us.shelf_id = s.id
               WHERE us.user_id = $1 AND s.id = $2 AND s.archived_at IS NULL
               RETURNING id, shelf_id, name, json_content,
                         created_at, updated_at, archived_at"#,
            user_id,
            fields.shelf_id,
            fields.name,
            fields.json_content,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Changes some of the name and content of the user's item, if the item
    /// and its shelf are active, and returns it, or `None` if they have no
    /// such active item.
    ///
    /// One statement: Postgres locks the row while it runs, so two changes at
    /// once each keep what the other changed, and none can slip in after an
    /// archive (of the item or of its shelf).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn update_active_item(
        &self,
        user_id: Uuid,
        item_id: Uuid,
        changes: &ItemFieldChanges<'_>,
    ) -> Result<Option<ItemRow>, Error> {
        sqlx::query_as!(
            ItemRow,
            r#"UPDATE items i
               SET name = coalesce($3, i.name),
                   json_content = coalesce($4, i.json_content),
                   updated_at = now()
               FROM shelves s, user_shelves us
               WHERE us.user_id = $1 AND i.id = $2
                 AND s.id = i.shelf_id AND us.shelf_id = s.id
                 AND i.archived_at IS NULL AND s.archived_at IS NULL
               RETURNING i.id, i.shelf_id, i.name, i.json_content,
                         i.created_at, i.updated_at, i.archived_at"#,
            user_id,
            item_id,
            changes.name,
            changes.json_content,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Archives the user's item or unarchives it, and returns it, or `None`
    /// if they have no item with this id. An archived item keeps the time it
    /// was first archived. Leaves `updated_at` alone: it tells when the
    /// item's content last changed.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn set_item_archived(
        &self,
        user_id: Uuid,
        item_id: Uuid,
        archived: bool,
    ) -> Result<Option<ItemSummaryRow>, Error> {
        sqlx::query_as!(
            ItemSummaryRow,
            r#"UPDATE items i
               SET archived_at = CASE WHEN $3::boolean THEN coalesce(i.archived_at, now()) END
               FROM user_shelves us
               WHERE us.user_id = $1 AND i.id = $2 AND us.shelf_id = i.shelf_id
               RETURNING i.id, i.shelf_id, i.name,
                         i.created_at, i.updated_at, i.archived_at"#,
            user_id,
            item_id,
            archived,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// The active items of one of the user's active shelves whose name
    /// contains `search_query` (case-insensitive substring), ordered by
    /// `sort`, starting after `cursor`, at most `limit`. A `None` query
    /// matches every active item. The shelf is checked in the query itself:
    /// only the user's active shelves are read, so a search on an archived or
    /// foreign shelf returns no row, and the core tells then why.
    ///
    /// `cursor` is the sort key (`created_at` or `updated_at`, per `sort`)
    /// and id of the previous page's last item: the keyset condition
    /// continues right after it. Each order is total (ties on the key are
    /// broken by id), so no row is skipped or repeated between pages, unless
    /// an update-based key changes between pages.
    ///
    /// `strpos` rather than `ILIKE`: the query is a plain substring, so its
    /// `%` and `_` mean themselves, not wildcards.
    ///
    /// The default order (`UpdatedAtDesc`) is served by
    /// `items_shelf_updated_idx`; the other orders sort one shelf's items in
    /// memory, which is cheap at this scale.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn search_items(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
        search_query: Option<&str>,
        sort: ItemSort,
        cursor: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<Vec<ItemRow>, Error> {
        let (key, id) = cursor.unzip();
        match sort {
            ItemSort::CreatedAtAsc => {
                sqlx::query_as!(
                    ItemRow,
                    "SELECT i.id, i.shelf_id, i.name, i.json_content,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.created_at, i.id) > ($4, $5))
                     ORDER BY i.created_at, i.id
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::CreatedAtDesc => {
                sqlx::query_as!(
                    ItemRow,
                    "SELECT i.id, i.shelf_id, i.name, i.json_content,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.created_at, i.id) < ($4, $5))
                     ORDER BY i.created_at DESC, i.id DESC
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::UpdatedAtAsc => {
                sqlx::query_as!(
                    ItemRow,
                    "SELECT i.id, i.shelf_id, i.name, i.json_content,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.updated_at, i.id) > ($4, $5))
                     ORDER BY i.updated_at, i.id
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::UpdatedAtDesc => {
                sqlx::query_as!(
                    ItemRow,
                    "SELECT i.id, i.shelf_id, i.name, i.json_content,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.updated_at, i.id) < ($4, $5))
                     ORDER BY i.updated_at DESC, i.id DESC
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
        }
        .map_err(Error::from)
    }

    /// The same search as `search_items`, without the items' content (faster,
    /// less data).
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn search_item_summaries(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
        search_query: Option<&str>,
        sort: ItemSort,
        cursor: Option<(OffsetDateTime, Uuid)>,
        limit: i64,
    ) -> Result<Vec<ItemSummaryRow>, Error> {
        let (key, id) = cursor.unzip();
        match sort {
            ItemSort::CreatedAtAsc => {
                sqlx::query_as!(
                    ItemSummaryRow,
                    "SELECT i.id, i.shelf_id, i.name,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.created_at, i.id) > ($4, $5))
                     ORDER BY i.created_at, i.id
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::CreatedAtDesc => {
                sqlx::query_as!(
                    ItemSummaryRow,
                    "SELECT i.id, i.shelf_id, i.name,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.created_at, i.id) < ($4, $5))
                     ORDER BY i.created_at DESC, i.id DESC
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::UpdatedAtAsc => {
                sqlx::query_as!(
                    ItemSummaryRow,
                    "SELECT i.id, i.shelf_id, i.name,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.updated_at, i.id) > ($4, $5))
                     ORDER BY i.updated_at, i.id
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
            ItemSort::UpdatedAtDesc => {
                sqlx::query_as!(
                    ItemSummaryRow,
                    "SELECT i.id, i.shelf_id, i.name,
                            i.created_at, i.updated_at, i.archived_at
                     FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
                     JOIN shelves s ON s.id = i.shelf_id AND s.archived_at IS NULL
                     WHERE us.user_id = $1 AND i.shelf_id = $2
                       AND i.archived_at IS NULL
                       AND ($3::text IS NULL OR strpos(lower(i.name), lower($3)) > 0)
                       AND ($4::timestamptz IS NULL OR (i.updated_at, i.id) < ($4, $5))
                     ORDER BY i.updated_at DESC, i.id DESC
                     LIMIT $6",
                    user_id,
                    shelf_id,
                    search_query,
                    key,
                    id,
                    limit,
                )
                .fetch_all(&self.pool)
                .await
            }
        }
        .map_err(Error::from)
    }

    /// The archived items of one of the user's shelves, oldest first, starting
    /// after `cursor`, at most `limit`, without their content.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn list_archived_items(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
        cursor: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<ItemSummaryRow>, Error> {
        sqlx::query_as!(
            ItemSummaryRow,
            "SELECT i.id, i.shelf_id, i.name,
                    i.created_at, i.updated_at, i.archived_at
             FROM items i JOIN user_shelves us ON us.shelf_id = i.shelf_id
             WHERE us.user_id = $1 AND i.shelf_id = $2 AND i.archived_at IS NOT NULL
               AND ($3::uuid IS NULL OR i.id > $3)
             ORDER BY i.id
             LIMIT $4",
            user_id,
            shelf_id,
            cursor,
            limit,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::from)
    }
}
