// Shelves: collections of items sharing the same structure, e.g. "Movies".
// That structure is a JSON Schema, which every item of the shelf follows.
//
// The rules:
// - a shelf has a name (several shelves may share one: the id tells them
//   apart), a description, and a JSON Schema describing an object,
// - an archived shelf is read-only, and out of the user's list of shelves.
//
// AI apps send several requests at once: each change is a single statement,
// so that two at once can't undo each other's changes, or change a shelf just
// archived.

use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use super::db::{ShelfFieldChanges, ShelfFields, ShelfRow, ShelfSummaryRow};
use super::{Core, Error, Page, PageRequest, check_length, check_name, check_page_limit, page_of};
use crate::auth::AuthUser;

pub use super::schema::Schema;

/// Longest description, in characters.
const MAX_DESCRIPTION_CHARS: usize = 2000;

/// A shelf.
pub struct Shelf {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// The JSON Schema every item of the shelf follows.
    pub json_schema: Schema,
    pub metadata: Metadata,
}

/// A shelf without its schema: what lists show.
pub struct ShelfSummary {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub metadata: Metadata,
}

/// What the app records about a shelf, besides what the user set.
// Clippy pedantic dislikes fields sharing a suffix (`_at`): it is the usual
// one for timestamps.
#[allow(clippy::struct_field_names)]
pub struct Metadata {
    pub created_at: OffsetDateTime,
    /// When the name, description or schema last changed.
    pub updated_at: OffsetDateTime,
    /// When the shelf was archived, `None` while it is active.
    pub archived_at: Option<OffsetDateTime>,
}

/// A shelf to create.
pub struct NewShelf {
    pub name: String,
    pub description: String,
    pub json_schema: Map<String, Value>,
}

/// Changes to a shelf: what is `None` stays as it is.
pub struct ShelfChanges {
    pub name: Option<String>,
    pub description: Option<String>,
    pub json_schema: Option<Map<String, Value>>,
}

impl Core {
    /// Creates a shelf for the user.
    ///
    /// # Errors
    /// `Invalid` if the shelf breaks a rule, `Storage` if the database fails.
    pub async fn create_shelf(&self, user: &AuthUser, new: NewShelf) -> Result<Shelf, Error> {
        let name = check_name(&new.name)?;
        let description = check_description(&new.description)?;
        let json_schema = Schema::validate(new.json_schema)?;
        let user_id = self.get_or_create_user(user).await?;

        let fields = ShelfFields {
            name,
            description,
            json_schema: json_schema.as_json(),
        };
        let row = self.db.insert_shelf(user_id, &fields).await?;
        shelf(row)
    }

    /// Changes some of the name, description and schema of one of the user's
    /// shelves.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived` or `Invalid` if the change can't be
    /// made, `Storage` if the database fails.
    pub async fn update_shelf(
        &self,
        user: &AuthUser,
        id: Uuid,
        changes: ShelfChanges,
    ) -> Result<Shelf, Error> {
        let ShelfChanges {
            name,
            description,
            json_schema,
        } = changes;
        if name.is_none() && description.is_none() && json_schema.is_none() {
            return Err(Error::Invalid(
                "Nothing to change: give a new name, description or json_schema.".to_string(),
            ));
        }
        let name = name.as_deref().map(check_name).transpose()?;
        let description = description.as_deref().map(check_description).transpose()?;
        let json_schema = json_schema.map(Schema::validate).transpose()?;
        let user_id = self.get_or_create_user(user).await?;

        // Once shelves have items, a new schema will be checked against all of
        // them, with the shelf locked meanwhile (specs.md, "Schema migration").
        let changes = ShelfFieldChanges {
            name,
            description,
            json_schema: json_schema.as_ref().map(Schema::as_json),
        };
        if let Some(row) = self.db.update_active_shelf(user_id, id, &changes).await? {
            return shelf(row);
        }
        // No active shelf with this id: say whether it is archived or missing.
        // (If it was unarchived in between, it was archived when the update
        // ran.)
        match self.db.find_shelf(user_id, id).await? {
            Some(_) => Err(Error::ShelfArchived(id)),
            None => Err(Error::ShelfNotFound(id)),
        }
    }

    /// Archives one of the user's shelves: it leaves their list of shelves and
    /// becomes read-only, until unarchived. Archiving an archived shelf does
    /// nothing (e.g. when a call is retried).
    ///
    /// # Errors
    /// `ShelfNotFound` if the user has no such shelf, `Storage` if the database
    /// fails.
    pub async fn archive_shelf(&self, user: &AuthUser, id: Uuid) -> Result<ShelfSummary, Error> {
        self.set_archived(user, id, true).await
    }

    /// Unarchives one of the user's shelves. Unarchiving an active shelf does
    /// nothing.
    ///
    /// # Errors
    /// `ShelfNotFound` if the user has no such shelf, `Storage` if the database
    /// fails.
    pub async fn unarchive_shelf(&self, user: &AuthUser, id: Uuid) -> Result<ShelfSummary, Error> {
        self.set_archived(user, id, false).await
    }

    async fn set_archived(
        &self,
        user: &AuthUser,
        id: Uuid,
        archived: bool,
    ) -> Result<ShelfSummary, Error> {
        let user_id = self.get_or_create_user(user).await?;
        let row = self
            .db
            .set_shelf_archived(user_id, id, archived)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        Ok(summary(row))
    }

    /// One of the user's shelves, archived or not.
    ///
    /// # Errors
    /// `ShelfNotFound` if the user has no such shelf, `Storage` if the database
    /// fails.
    pub async fn get_shelf(&self, user: &AuthUser, id: Uuid) -> Result<Shelf, Error> {
        let user_id = self.get_or_create_user(user).await?;
        let row = self
            .db
            .find_shelf(user_id, id)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        shelf(row)
    }

    /// The user's archived shelves, or their active ones, oldest first, one
    /// page at a time.
    ///
    /// # Errors
    /// `Invalid` (a `limit` out of range) or `Storage` if the database fails.
    pub async fn list_shelves(
        &self,
        user: &AuthUser,
        archived: bool,
        page: PageRequest,
    ) -> Result<Page<ShelfSummary>, Error> {
        let limit = check_page_limit(page.limit)?;
        let user_id = self.get_or_create_user(user).await?;
        // One extra row is read, to know whether a next page exists.
        let rows = self
            .db
            .list_shelves(user_id, archived, page.cursor, i64::from(limit) + 1)
            .await?;
        Ok(page_of(
            rows.into_iter().map(summary).collect(),
            limit,
            |shelf: &ShelfSummary| shelf.id,
        ))
    }
}

/// The description, without the spaces around it. It may be empty.
fn check_description(description: &str) -> Result<&str, Error> {
    let description = description.trim();
    check_length("description", description, MAX_DESCRIPTION_CHARS)?;
    Ok(description)
}

fn shelf(row: ShelfRow) -> Result<Shelf, Error> {
    let json_schema = Schema::from_stored(row.json_schema)?;
    Ok(Shelf {
        id: row.id,
        name: row.name,
        description: row.description,
        json_schema,
        metadata: Metadata {
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        },
    })
}

fn summary(row: ShelfSummaryRow) -> ShelfSummary {
    ShelfSummary {
        id: row.id,
        name: row.name,
        description: row.description,
        metadata: Metadata {
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        },
    }
}
