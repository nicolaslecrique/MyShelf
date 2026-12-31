// Shelves, and which user can use them (`user_shelves`). A shelf is only ever
// reached through its user's row there: that is how every query below keeps
// to the user's own shelves.

use time::OffsetDateTime;
use uuid::Uuid;

use super::{Db, Error};

/// A shelf, as stored.
pub struct ShelfRow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// JSON text.
    pub json_schema: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// A shelf without its schema, as stored: what lists need.
pub struct ShelfSummaryRow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// What a user sets on a shelf, ready to store.
pub struct ShelfFields<'a> {
    pub name: &'a str,
    pub description: &'a str,
    /// JSON text.
    pub json_schema: &'a str,
}

/// Changes to what a user set on a shelf, ready to store: what is `None`
/// stays as it is.
pub struct ShelfFieldChanges<'a> {
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    /// JSON text.
    pub json_schema: Option<&'a str>,
}

impl Db {
    /// The user's shelf with this id, if they have one.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn find_shelf(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
    ) -> Result<Option<ShelfRow>, Error> {
        sqlx::query_as!(
            ShelfRow,
            "SELECT s.id, s.name, s.description, s.json_schema,
                    s.created_at, s.updated_at, s.archived_at
             FROM user_shelves us JOIN shelves s ON s.id = us.shelf_id
             WHERE us.user_id = $1 AND us.shelf_id = $2",
            user_id,
            shelf_id,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// The user's archived shelves, or their other (active) shelves, oldest
    /// first, starting after `cursor`, at most `limit`.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn list_shelves(
        &self,
        user_id: Uuid,
        archived: bool,
        cursor: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<ShelfSummaryRow>, Error> {
        // Ids are `uuidv7()`s: ordering by id lists the oldest shelves first,
        // and `s.id > $3` continues right after the previous page's last one.
        sqlx::query_as!(
            ShelfSummaryRow,
            "SELECT s.id, s.name, s.description,
                    s.created_at, s.updated_at, s.archived_at
             FROM user_shelves us JOIN shelves s ON s.id = us.shelf_id
             WHERE us.user_id = $1 AND (s.archived_at IS NOT NULL) = $2
               AND ($3::uuid IS NULL OR s.id > $3)
             ORDER BY s.id
             LIMIT $4",
            user_id,
            archived,
            cursor,
            limit,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Changes some of the name, description and schema of the user's shelf,
    /// if it is active, and returns it, or `None` if they have no such active
    /// shelf.
    ///
    /// One statement: Postgres locks the row while it runs, so two changes at
    /// once each keep what the other changed, and none can slip in after an
    /// archive.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn update_active_shelf(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
        changes: &ShelfFieldChanges<'_>,
    ) -> Result<Option<ShelfRow>, Error> {
        sqlx::query_as!(
            ShelfRow,
            r#"UPDATE shelves s
               SET name = coalesce($3, s.name),
                   description = coalesce($4, s.description),
                   json_schema = coalesce($5, s.json_schema),
                   updated_at = now()
               FROM user_shelves us
               WHERE us.user_id = $1 AND us.shelf_id = $2 AND s.id = us.shelf_id
                 AND s.archived_at IS NULL
               RETURNING s.id, s.name, s.description, s.json_schema,
                         s.created_at, s.updated_at, s.archived_at"#,
            user_id,
            shelf_id,
            changes.name,
            changes.description,
            changes.json_schema,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Archives the user's shelf or unarchives it, and returns it, or `None`
    /// if they have no shelf with this id. An archived shelf keeps the time it
    /// was first archived. Leaves `updated_at` alone: it tells when the
    /// shelf's content last changed.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn set_shelf_archived(
        &self,
        user_id: Uuid,
        shelf_id: Uuid,
        archived: bool,
    ) -> Result<Option<ShelfSummaryRow>, Error> {
        sqlx::query_as!(
            ShelfSummaryRow,
            r#"UPDATE shelves s
               SET archived_at = CASE WHEN $3::boolean THEN coalesce(s.archived_at, now()) END
               FROM user_shelves us
               WHERE us.user_id = $1 AND us.shelf_id = $2 AND s.id = us.shelf_id
               RETURNING s.id, s.name, s.description,
                         s.created_at, s.updated_at, s.archived_at"#,
            user_id,
            shelf_id,
            archived,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Creates a shelf for the user and returns it.
    ///
    /// One statement, so the shelf and its link to the user are created
    /// together or not at all: a data-modifying `WITH` always runs to
    /// completion, even though the final `SELECT` doesn't read `link`.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn insert_shelf(
        &self,
        user_id: Uuid,
        fields: &ShelfFields<'_>,
    ) -> Result<ShelfRow, Error> {
        sqlx::query_as!(
            ShelfRow,
            r#"WITH s AS (
                   INSERT INTO shelves (name, description, json_schema)
                   VALUES ($1, $2, $3)
                   RETURNING id, name, description, json_schema,
                             created_at, updated_at, archived_at
               ), link AS (
                   INSERT INTO user_shelves (user_id, shelf_id)
                   SELECT $4, id FROM s
               )
               SELECT id AS "id!", name AS "name!", description AS "description!",
                      json_schema AS "json_schema!", created_at AS "created_at!",
                      updated_at AS "updated_at!", archived_at
               FROM s"#,
            fields.name,
            fields.description,
            fields.json_schema,
            user_id,
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::from)
    }
}
