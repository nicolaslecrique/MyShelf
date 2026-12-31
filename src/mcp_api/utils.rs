// Shared by the shelf and item tools: the `Metadata` result type (both kinds of
// resources carry timestamps), the error mapper, and the JSON Schemas of times
// (which schemars can't derive for `time`'s types).

use schemars::JsonSchema;
use serde::Serialize;
use time::OffsetDateTime;

use crate::core::{items, shelves};

/// What `MyShelf` records about a resource (shelf or item). Times are RFC 3339,
/// in UTC.
#[derive(Serialize, JsonSchema)]
// Clippy pedantic dislikes fields sharing a suffix (`_at`): these names are
// what the AI reads, and the usual ones for timestamps.
#[allow(clippy::struct_field_names)]
pub(super) struct Metadata {
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(schema_with = "date_time")]
    pub created_at: OffsetDateTime,
    /// When the resource's user-set fields last changed.
    #[serde(with = "time::serde::rfc3339")]
    #[schemars(schema_with = "date_time")]
    pub updated_at: OffsetDateTime,
    /// When the resource was archived; null while it is active.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schemars(schema_with = "optional_date_time")]
    pub archived_at: Option<OffsetDateTime>,
}

/// The JSON Schema of a timestamp, which schemars can't derive for `time`'s type.
pub(super) fn date_time(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": "string", "format": "date-time" })
}

/// The JSON Schema of an optional timestamp.
pub(super) fn optional_date_time(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": ["string", "null"], "format": "date-time" })
}

/// What a tool tells the AI when the core refuses or fails a request. Storage
/// failures are logged here: the AI only learns that storage is unavailable.
// By value: it is called as `.map_err(tool_error)`.
#[allow(clippy::needless_pass_by_value)]
pub(super) fn tool_error(error: crate::core::Error) -> String {
    if let crate::core::Error::Storage(cause) = &error {
        // `{:#}`: the error and its causes, on one line.
        let error = format!("{cause:#}");
        tracing::error!(error, "database error");
    }
    error.to_string()
}

impl From<shelves::Metadata> for Metadata {
    fn from(metadata: shelves::Metadata) -> Self {
        Self {
            created_at: metadata.created_at,
            updated_at: metadata.updated_at,
            archived_at: metadata.archived_at,
        }
    }
}

impl From<items::Metadata> for Metadata {
    fn from(metadata: items::Metadata) -> Self {
        Self {
            created_at: metadata.created_at,
            updated_at: metadata.updated_at,
            archived_at: metadata.archived_at,
        }
    }
}
