// Shelves, and which user can use them (`user_shelves`). A shelf is only ever
// reached through its user's row there: that is how every query below keeps
// to the user's own shelves.

use sqlx::PgExecutor;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{Db, Error, Tx};

/// A shelf, as stored.
pub struct ShelfRow {
    pub id: Uuid,
    pub title: String,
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
    pub title: String,
    pub description: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
}

/// What a user sets on a shelf, ready to store.
pub struct ShelfFields<'a> {
    pub title: &'a str,
    pub description: &'a str,
    /// JSON text.
    pub json_schema: &'a str,
}

// Reads are written once, for any executor: the pool (`Db`) or a transaction
// (`Tx`).

async fn find_shelf<'e>(
    executor: impl PgExecutor<'e>,
    user_id: Uuid,
    shelf_id: Uuid,
) -> Result<Option<ShelfRow>, Error> {
    sqlx::query_as!(
        ShelfRow,
        "SELECT s.id, s.title, s.description, s.json_schema,
                s.created_at, s.updated_at, s.archived_at
         FROM user_shelves us JOIN shelves s ON s.id = us.shelf_id
         WHERE us.user_id = $1 AND us.shelf_id = $2",
        user_id,
        shelf_id,
    )
    .fetch_optional(executor)
    .await
    .map_err(Error::from)
}

async fn list_shelves<'e>(
    executor: impl PgExecutor<'e>,
    user_id: Uuid,
    archived: bool,
) -> Result<Vec<ShelfSummaryRow>, Error> {
    // Ids are `uuidv7()`s: ordering by id lists the oldest shelves first.
    sqlx::query_as!(
        ShelfSummaryRow,
        "SELECT s.id, s.title, s.description,
                s.created_at, s.updated_at, s.archived_at
         FROM user_shelves us JOIN shelves s ON s.id = us.shelf_id
         WHERE us.user_id = $1 AND (s.archived_at IS NOT NULL) = $2
         ORDER BY s.id",
        user_id,
        archived,
    )
    .fetch_all(executor)
    .await
    .map_err(Error::from)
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
        find_shelf(&self.pool, user_id, shelf_id).await
    }

    /// The user's archived shelves, or their other (active) shelves, oldest
    /// first.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn list_shelves(
        &self,
        user_id: Uuid,
        archived: bool,
    ) -> Result<Vec<ShelfSummaryRow>, Error> {
        list_shelves(&self.pool, user_id, archived).await
    }
}

impl Tx {
    /// Like [`Db::find_shelf`], in this transaction.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn find_shelf(
        &mut self,
        user_id: Uuid,
        shelf_id: Uuid,
    ) -> Result<Option<ShelfRow>, Error> {
        find_shelf(&mut *self.tx, user_id, shelf_id).await
    }

    /// Like [`Db::list_shelves`], in this transaction.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn list_shelves(
        &mut self,
        user_id: Uuid,
        archived: bool,
    ) -> Result<Vec<ShelfSummaryRow>, Error> {
        list_shelves(&mut *self.tx, user_id, archived).await
    }

    /// Creates a shelf for the user.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn insert_shelf(
        &mut self,
        user_id: Uuid,
        fields: &ShelfFields<'_>,
    ) -> Result<ShelfRow, Error> {
        let row = sqlx::query_as!(
            ShelfRow,
            "INSERT INTO shelves (title, description, json_schema) VALUES ($1, $2, $3)
             RETURNING id, title, description, json_schema, created_at, updated_at, archived_at",
            fields.title,
            fields.description,
            fields.json_schema,
        )
        .fetch_one(&mut *self.tx)
        .await?;
        sqlx::query!(
            "INSERT INTO user_shelves (user_id, shelf_id) VALUES ($1, $2)",
            user_id,
            row.id,
        )
        .execute(&mut *self.tx)
        .await?;
        Ok(row)
    }

    /// Replaces the title, description and schema of the user's shelf, and
    /// returns it, or `None` if they have no shelf with this id.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn update_shelf(
        &mut self,
        user_id: Uuid,
        shelf_id: Uuid,
        fields: &ShelfFields<'_>,
    ) -> Result<Option<ShelfRow>, Error> {
        sqlx::query_as!(
            ShelfRow,
            r#"UPDATE shelves s
               SET title = $3, description = $4, json_schema = $5, updated_at = now()
               FROM user_shelves us
               WHERE us.user_id = $1 AND us.shelf_id = $2 AND s.id = us.shelf_id
               RETURNING s.id, s.title, s.description, s.json_schema,
                         s.created_at, s.updated_at, s.archived_at"#,
            user_id,
            shelf_id,
            fields.title,
            fields.description,
            fields.json_schema,
        )
        .fetch_optional(&mut *self.tx)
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
        &mut self,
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
               RETURNING s.id, s.title, s.description,
                         s.created_at, s.updated_at, s.archived_at"#,
            user_id,
            shelf_id,
            archived,
        )
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(Error::from)
    }
}
