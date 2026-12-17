// The shelf tools' parameter and result types, and their conversions from the
// core types. Declared here (not in the core) because their doc comments are
// written for the AI: rmcp sends them as descriptions in the tools' JSON
// Schemas.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::core::shelves;

use super::utils::Metadata;

/// The parameters of `create_shelf`.
// `deny_unknown_fields`: a misspelled parameter is an error the AI reads,
// rather than silently ignored.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateShelf {
    /// Short name of the kind of items stored, e.g. "Movies".
    pub name: String,
    /// What the shelf holds and what it is for, e.g. "Movies I watched or want
    /// to watch". Helps pick the right shelf later.
    pub description: String,
    /// JSON Schema of one item: an object whose properties are the information
    /// stored about each item, e.g. `{"type": "object", "properties": {"title":
    /// {"type": "string"}, "watched": {"type": "boolean"}}, "required":
    /// ["title"]}`. References (`$ref`) must stay inside the schema.
    pub json_schema: Map<String, Value>,
}

/// The parameters of `update_shelf`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateShelf {
    /// The shelf's id.
    pub id: Uuid,
    /// The new name. Leave out to keep the current one.
    pub name: Option<String>,
    /// The new description. Leave out to keep the current one.
    pub description: Option<String>,
    /// The new JSON Schema of one item, replacing the whole current one (same
    /// rules as in `create_shelf`). Leave out to keep the current one.
    pub json_schema: Option<Map<String, Value>>,
}

/// The parameters of the tools acting on one shelf.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ShelfId {
    /// The shelf's id.
    pub id: Uuid,
}

/// A shelf.
#[derive(Serialize, JsonSchema)]
pub(super) struct Shelf {
    /// The shelf's id, which the other shelf tools take.
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// The JSON Schema every item of the shelf follows.
    pub json_schema: Map<String, Value>,
    pub metadata: Metadata,
}

/// A shelf, without its schema (see `get_shelf`).
#[derive(Serialize, JsonSchema)]
pub(super) struct ShelfSummary {
    /// The shelf's id, which the other shelf tools take.
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub metadata: Metadata,
}

/// A list of shelves. (A JSON object, not a bare array: MCP clients may only
/// accept objects as structured results.)
#[derive(Serialize, JsonSchema)]
pub(super) struct ShelfList {
    pub shelves: Vec<ShelfSummary>,
}

impl From<shelves::Shelf> for Shelf {
    fn from(shelf: shelves::Shelf) -> Self {
        Self {
            id: shelf.id,
            name: shelf.name,
            description: shelf.description,
            json_schema: shelf.json_schema.into_map(),
            metadata: shelf.metadata.into(),
        }
    }
}

impl From<shelves::ShelfSummary> for ShelfSummary {
    fn from(shelf: shelves::ShelfSummary) -> Self {
        Self {
            id: shelf.id,
            name: shelf.name,
            description: shelf.description,
            metadata: shelf.metadata.into(),
        }
    }
}
