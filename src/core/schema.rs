// A JSON Schema validated by the app: every item of a shelf follows it.

use jsonschema::PatternOptions;
use serde_json::{Map, Value};

use super::Error;

/// Largest JSON Schema, in bytes of (compact) JSON.
const MAX_JSON_SCHEMA_BYTES: usize = 64 * 1024;

/// A JSON Schema that passed `Schema::validate`: it describes an object, fits
/// the size limit, has no external `$ref`, and its patterns compile. Only
/// that check builds one, so holding a `Schema` means the schema is valid.
pub struct Schema {
    value: Map<String, Value>,
    /// The schema as compact JSON text, as stored in the database.
    json: Box<str>,
}

impl Schema {
    /// The schema as compact JSON text, for the database.
    pub fn as_json(&self) -> &str {
        &self.json
    }

    /// The schema as a JSON object, consuming `self`.
    pub fn into_map(self) -> Map<String, Value> {
        self.value
    }

    /// A schema read back from the database: the app stored this JSON itself,
    /// after validating it, so only the parsing can fail here, if the database
    /// returns something else than what was written.
    pub(crate) fn from_stored(json: String) -> Result<Self, Error> {
        let value = serde_json::from_str::<Map<String, Value>>(&json).map_err(|error| {
            Error::Storage(anyhow::Error::new(error).context("reading a stored json_schema"))
        })?;
        Ok(Self {
            value,
            json: json.into_boxed_str(),
        })
    }

    /// Checks that an item's content follows this schema.
    ///
    /// # Errors
    /// `Invalid` if the content doesn't follow the schema, `Storage` if the
    /// validator can't be built (this schema passed `Schema::validate`, so
    /// that would mean the database returns something else than what was
    /// written).
    pub(crate) fn check_content(&self, instance: &Value) -> Result<(), Error> {
        // The same options as `validate`: no network access, linear-time
        // patterns.
        let validator = jsonschema::options()
            .offline()
            .with_pattern_options(PatternOptions::regex())
            .build(&Value::Object(self.value.clone()))
            .map_err(|error| {
                Error::Storage(
                    anyhow::Error::new(error).context("building a validator from a stored schema"),
                )
            })?;
        validator.validate(instance).map_err(|error| {
            Error::Invalid(format!(
                "The json_content doesn't follow the shelf's json_schema: {error}."
            ))
        })
    }

    /// The schema, if it is a valid JSON Schema describing an object (items
    /// are records), small enough and self-contained. This is the only way to
    /// build a `Schema` from untrusted input.
    pub(crate) fn validate(schema: Map<String, Value>) -> Result<Schema, Error> {
        let json = Value::Object(schema.clone()).to_string();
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
            .build(&Value::Object(schema.clone()))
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
        Ok(Schema {
            value: schema,
            json: json.into_boxed_str(),
        })
    }
}
