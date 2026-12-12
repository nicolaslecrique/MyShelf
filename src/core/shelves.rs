// Shelves: collections of items sharing the same structure, e.g. "Movies".
// That structure is a JSON Schema, which every item of the shelf follows.
//
// The rules:
// - a shelf has a title, unique (ignoring case) among the user's active
//   shelves, a description, and a JSON Schema describing an object,
// - an archived shelf is read-only, and out of the user's list of shelves,
// - every change locks the user's shelves (`Tx::lock_user`) for the time of
//   its checks and its write, so that two requests at once (AI apps send
//   several) can't both pass a check that only one of them would.

use jsonschema::PatternOptions;
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use super::db::{ShelfFields, ShelfRow, ShelfSummaryRow, Tx};
use super::{Core, Error};
use crate::auth::AuthUser;

/// Longest title, in characters.
const MAX_TITLE_CHARS: usize = 200;
/// Longest description, in characters.
const MAX_DESCRIPTION_CHARS: usize = 2000;
/// Largest JSON Schema, in bytes of (compact) JSON.
const MAX_JSON_SCHEMA_BYTES: usize = 64 * 1024;

/// A shelf.
pub struct Shelf {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    /// The JSON Schema every item of the shelf follows.
    pub json_schema: Value,
    pub metadata: Metadata,
}

/// A shelf without its schema: what lists show.
pub struct ShelfSummary {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub metadata: Metadata,
}

/// What the app records about a shelf, besides what the user set.
// Clippy pedantic dislikes fields sharing a suffix (`_at`): it is the usual
// one for timestamps.
#[allow(clippy::struct_field_names)]
pub struct Metadata {
    pub created_at: OffsetDateTime,
    /// When the title, description or schema last changed.
    pub updated_at: OffsetDateTime,
    /// When the shelf was archived, `None` while it is active.
    pub archived_at: Option<OffsetDateTime>,
}

/// A shelf to create.
pub struct NewShelf {
    pub title: String,
    pub description: String,
    pub json_schema: Value,
}

/// Changes to a shelf: what is `None` stays as it is.
pub struct ShelfChanges {
    pub title: Option<String>,
    pub description: Option<String>,
    pub json_schema: Option<Value>,
}

impl Core {
    /// Creates a shelf for the user.
    ///
    /// # Errors
    /// `Invalid` or `TitleTaken` if the shelf breaks a rule, `Storage` if the
    /// database fails.
    pub async fn create_shelf(&self, user: &AuthUser, new: NewShelf) -> Result<Shelf, Error> {
        let title = check_title(&new.title)?;
        let description = check_description(&new.description)?;
        let json_schema = check_json_schema(&new.json_schema)?;
        let user_id = self.user_id(user).await?;

        let mut tx = self.db.begin().await?;
        tx.lock_user(user_id).await?;
        check_title_free(&mut tx, user_id, title, None).await?;
        let fields = ShelfFields {
            title,
            description,
            json_schema: &json_schema,
        };
        let row = tx.insert_shelf(user_id, &fields).await?;
        tx.commit().await?;
        shelf(row)
    }

    /// Changes some of the title, description and schema of one of the user's
    /// shelves.
    ///
    /// # Errors
    /// `ShelfNotFound`, `ShelfArchived`, `Invalid` or `TitleTaken` if the change
    /// can't be made, `Storage` if the database fails.
    pub async fn update_shelf(
        &self,
        user: &AuthUser,
        id: Uuid,
        changes: ShelfChanges,
    ) -> Result<Shelf, Error> {
        if changes.title.is_none() && changes.description.is_none() && changes.json_schema.is_none()
        {
            return Err(Error::Invalid(
                "Nothing to change: give a new title, description or json_schema.".to_string(),
            ));
        }
        let title = changes.title.as_deref().map(check_title).transpose()?;
        let description = changes
            .description
            .as_deref()
            .map(check_description)
            .transpose()?;
        let json_schema = changes
            .json_schema
            .as_ref()
            .map(check_json_schema)
            .transpose()?;
        let user_id = self.user_id(user).await?;

        let mut tx = self.db.begin().await?;
        tx.lock_user(user_id).await?;
        let current = tx
            .find_shelf(user_id, id)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        if current.archived_at.is_some() {
            return Err(Error::ShelfArchived(id));
        }
        if let Some(title) = title {
            check_title_free(&mut tx, user_id, title, Some(id)).await?;
        }
        // Once shelves have items, a new schema will be checked against all of
        // them here (specs.md, "Schema migration").
        let fields = ShelfFields {
            title: title.unwrap_or(&current.title),
            description: description.unwrap_or(&current.description),
            json_schema: json_schema.as_deref().unwrap_or(&current.json_schema),
        };
        let row = tx
            .update_shelf(user_id, id, &fields)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        tx.commit().await?;
        shelf(row)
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
    /// `ShelfNotFound` if the user has no such shelf, `TitleTaken` if an active
    /// shelf now has its title, `Storage` if the database fails.
    pub async fn unarchive_shelf(&self, user: &AuthUser, id: Uuid) -> Result<ShelfSummary, Error> {
        self.set_archived(user, id, false).await
    }

    async fn set_archived(
        &self,
        user: &AuthUser,
        id: Uuid,
        archived: bool,
    ) -> Result<ShelfSummary, Error> {
        let user_id = self.user_id(user).await?;
        let mut tx = self.db.begin().await?;
        tx.lock_user(user_id).await?;
        if !archived {
            // Back among the active shelves: its title must be free there.
            let current = tx
                .find_shelf(user_id, id)
                .await?
                .ok_or(Error::ShelfNotFound(id))?;
            check_title_free(&mut tx, user_id, &current.title, Some(id)).await?;
        }
        let row = tx
            .set_shelf_archived(user_id, id, archived)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        tx.commit().await?;
        Ok(summary(row))
    }

    /// One of the user's shelves, archived or not.
    ///
    /// # Errors
    /// `ShelfNotFound` if the user has no such shelf, `Storage` if the database
    /// fails.
    pub async fn get_shelf(&self, user: &AuthUser, id: Uuid) -> Result<Shelf, Error> {
        let user_id = self.user_id(user).await?;
        let row = self
            .db
            .find_shelf(user_id, id)
            .await?
            .ok_or(Error::ShelfNotFound(id))?;
        shelf(row)
    }

    /// The user's archived shelves, or their active ones, oldest first.
    ///
    /// # Errors
    /// `Storage` if the database fails.
    pub async fn list_shelves(
        &self,
        user: &AuthUser,
        archived: bool,
    ) -> Result<Vec<ShelfSummary>, Error> {
        let user_id = self.user_id(user).await?;
        let rows = self.db.list_shelves(user_id, archived).await?;
        Ok(rows.into_iter().map(summary).collect())
    }
}

/// The title, without the spaces around it.
fn check_title(title: &str) -> Result<&str, Error> {
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::Invalid("The title can't be empty.".to_string()));
    }
    check_length("title", title, MAX_TITLE_CHARS)?;
    Ok(title)
}

/// The description, without the spaces around it. It may be empty.
fn check_description(description: &str) -> Result<&str, Error> {
    let description = description.trim();
    check_length("description", description, MAX_DESCRIPTION_CHARS)?;
    Ok(description)
}

fn check_length(field: &str, value: &str, max_chars: usize) -> Result<(), Error> {
    let chars = value.chars().count();
    if chars > max_chars {
        return Err(Error::Invalid(format!(
            "The {field} is too long: {chars} characters, the maximum is {max_chars}."
        )));
    }
    Ok(())
}

/// The schema as JSON text, if it is a valid JSON Schema describing an object
/// (items are records), small enough and self-contained.
fn check_json_schema(schema: &Value) -> Result<String, Error> {
    let json = schema.to_string();
    if json.len() > MAX_JSON_SCHEMA_BYTES {
        return Err(Error::Invalid(format!(
            "The json_schema is too large: {} bytes of JSON, the maximum is {MAX_JSON_SCHEMA_BYTES}.",
            json.len()
        )));
    }
    if schema.get("type").and_then(Value::as_str) != Some("object") {
        return Err(Error::Invalid(
            r#"The json_schema must describe an object, each item being one: its root needs "type": "object"."#
                .to_string(),
        ));
    }
    // Building a validator checks the schema against its meta-schema (draft
    // 2020-12 unless its `$schema` names another) and compiles its patterns.
    jsonschema::options()
        // A `$ref` to anything outside the schema is an error: the server
        // must never fetch a URL (or read a file) chosen by a user.
        .offline()
        // The `regex` crate matches in linear time, so that no pattern can
        // make validating an item take forever (ReDoS). Patterns it can't
        // compile (e.g. look-arounds) are refused now rather than when items
        // are validated.
        .with_pattern_options(PatternOptions::regex())
        .build(schema)
        .map_err(|error| {
            // Where in the schema, as a JSON Pointer (empty for the root).
            let at = match error.instance_path().as_str() {
                "" => String::new(),
                path => format!(" (at {path})"),
            };
            Error::Invalid(format!(
                "The json_schema is not a valid JSON Schema: {error}{at}."
            ))
        })?;
    Ok(json)
}

/// Fails with `TitleTaken` if one of the user's active shelves, other than
/// `shelf_id`, has this title, ignoring case.
async fn check_title_free(
    tx: &mut Tx,
    user_id: Uuid,
    title: &str,
    shelf_id: Option<Uuid>,
) -> Result<(), Error> {
    let title = title.to_lowercase();
    let active = tx.list_shelves(user_id, false).await?;
    match active
        .into_iter()
        .find(|other| Some(other.id) != shelf_id && other.title.to_lowercase() == title)
    {
        Some(other) => Err(Error::TitleTaken(other.title)),
        None => Ok(()),
    }
}

fn shelf(row: ShelfRow) -> Result<Shelf, Error> {
    // The app stored this JSON itself, so this fails only if the database
    // returns something else than what was written.
    let json_schema = serde_json::from_str(&row.json_schema).map_err(|error| {
        Error::Storage(anyhow::Error::new(error).context("reading a stored json_schema"))
    })?;
    Ok(Shelf {
        id: row.id,
        title: row.title,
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
        title: row.title,
        description: row.description,
        metadata: Metadata {
            created_at: row.created_at,
            updated_at: row.updated_at,
            archived_at: row.archived_at,
        },
    }
}
