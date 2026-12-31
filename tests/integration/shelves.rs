//! End-to-end tests of the shelf tools (`create_shelf`, `update_shelf`,
//! `archive_shelf`, `unarchive_shelf`, `list_shelves`, `list_archived_shelves`,
//! `get_shelf`): a logged-in MCP client calls them over HTTP, like an AI app.

use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{Peer, RoleClient};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::provider::FakeProvider;
use crate::support::{TestServer, count, delete_database, text};

const SHELF_TOOLS: [&str; 7] = [
    "create_shelf",
    "update_shelf",
    "archive_shelf",
    "unarchive_shelf",
    "list_shelves",
    "list_archived_shelves",
    "get_shelf",
];

/// Calls `tool` with `arguments`, a JSON object.
async fn call(peer: &Peer<RoleClient>, tool: &'static str, arguments: Value) -> CallToolResult {
    let Value::Object(arguments) = arguments else {
        panic!("arguments must be an object: {arguments}");
    };
    peer.call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .expect("call_tool failed")
}

/// Calls `tool`, which must succeed, and returns its structured result.
async fn ok(peer: &Peer<RoleClient>, tool: &'static str, arguments: Value) -> Value {
    let result = call(peer, tool, arguments).await;
    assert_eq!(result.is_error, Some(false), "{tool}: {result:?}");
    result.structured_content.expect("structured content")
}

/// Calls `tool`, which must fail with a tool error (which the AI reads), and
/// returns its message.
async fn refused(peer: &Peer<RoleClient>, tool: &'static str, arguments: Value) -> String {
    let result = call(peer, tool, arguments).await;
    assert_eq!(result.is_error, Some(true), "{tool}: {result:?}");
    text(&result).to_string()
}

/// Creates a shelf, which must succeed, and returns it.
async fn create(peer: &Peer<RoleClient>, name: &str) -> Value {
    ok(
        peer,
        "create_shelf",
        json!({
            "name": name,
            "description": "Movies I want to watch",
            "json_schema": movies_schema(),
        }),
    )
    .await
}

/// The schema of user story 1 (specs.md). Its properties are not in
/// alphabetical order, to check that they stay as given.
fn movies_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "imdb_url": { "type": "string", "format": "uri" },
            "category": { "type": "string" },
            "recommended_by": { "type": "string" },
        },
        "required": ["title"],
    })
}

/// The shelf as `list_shelves` shows it: without its schema.
fn summary(shelf: &Value) -> Value {
    let mut summary = shelf.clone();
    summary.as_object_mut().unwrap().remove("json_schema");
    summary
}

/// A timestamp of a tool result (RFC 3339 text), to compare with another.
fn time(value: &Value) -> OffsetDateTime {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("not a time: {value}"));
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

/// The first steps of user story 1 (specs.md): create a shelf, find it again.
#[sqlx::test(migrations = false)]
async fn created_shelves_can_be_listed_and_read(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;

    // Every shelf tool declares the shape of its result, for apps built on it.
    let tools = client.list_all_tools().await.unwrap();
    for name in SHELF_TOOLS {
        let tool = tools.iter().find(|t| t.name == name);
        assert!(
            tool.is_some_and(|t| t.output_schema.is_some()),
            "{name}: {tools:?}"
        );
    }

    let shelf = ok(
        &client,
        "create_shelf",
        json!({
            "name": "  Movies to watch ",
            "description": "Movies I want to watch",
            "json_schema": movies_schema(),
        }),
    )
    .await;
    let id = shelf["id"].as_str().unwrap();
    assert_eq!(shelf["name"], "Movies to watch", "trimmed");
    assert_eq!(shelf["description"], "Movies I want to watch");
    assert_eq!(shelf["json_schema"], movies_schema());
    // `==` on JSON objects ignores the order of their keys: check it here.
    let properties: Vec<_> = shelf["json_schema"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(
        properties,
        ["title", "imdb_url", "category", "recommended_by"]
    );
    let metadata = &shelf["metadata"];
    assert_eq!(metadata["updated_at"], metadata["created_at"]);
    assert_eq!(metadata["archived_at"], Value::Null);

    assert_eq!(ok(&client, "get_shelf", json!({ "id": id })).await, shelf);
    assert_eq!(
        ok(&client, "list_shelves", json!({})).await,
        json!({ "shelves": [summary(&shelf)], "next_cursor": null })
    );
    assert_eq!(
        ok(&client, "list_archived_shelves", json!({})).await,
        json!({ "shelves": [], "next_cursor": null })
    );
}

/// Lists come one page at a time: `limit` shelves per call, and `next_cursor`
/// to pass as `cursor` for the following page, until it is `null`.
#[sqlx::test(migrations = false)]
async fn lists_are_paginated_with_a_cursor(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;

    let mut ids = Vec::new();
    for name in ["A", "B", "C", "D", "E"] {
        ids.push(create(&client, name).await["id"].clone());
    }
    let listed = |page: &Value| {
        page["shelves"]
            .as_array()
            .unwrap()
            .iter()
            .map(|shelf| shelf["id"].clone())
            .collect::<Vec<_>>()
    };

    // Pages of 2, 2 and 1.
    let page1 = ok(&client, "list_shelves", json!({ "limit": 2 })).await;
    assert_eq!(listed(&page1), ids[0..2].to_vec());
    assert_eq!(page1["next_cursor"], ids[1]);
    let page2 = ok(
        &client,
        "list_shelves",
        json!({ "limit": 2, "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(listed(&page2), ids[2..4].to_vec());
    assert_eq!(page2["next_cursor"], ids[3]);
    let page3 = ok(
        &client,
        "list_shelves",
        json!({ "limit": 2, "cursor": page2["next_cursor"] }),
    )
    .await;
    assert_eq!(listed(&page3), ids[4..5].to_vec());
    assert_eq!(page3["next_cursor"], Value::Null);

    // The archived list pages the same way.
    for id in &ids[0..3] {
        ok(&client, "archive_shelf", json!({ "id": id })).await;
    }
    let page1 = ok(&client, "list_archived_shelves", json!({ "limit": 2 })).await;
    assert_eq!(listed(&page1), ids[0..2].to_vec());
    assert_eq!(page1["next_cursor"], ids[1]);
    let page2 = ok(
        &client,
        "list_archived_shelves",
        json!({ "limit": 2, "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(listed(&page2), ids[2..3].to_vec());
    assert_eq!(page2["next_cursor"], Value::Null);
}

/// The rest of user story 1: rename the shelf, then add a property to its
/// items. An update changes only what it is given.
#[sqlx::test(migrations = false)]
async fn updates_change_only_what_is_given(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create(&client, "Movies to watch").await;
    let id = shelf["id"].as_str().unwrap();

    let renamed = ok(
        &client,
        "update_shelf",
        json!({ "id": id, "name": "Movies" }),
    )
    .await;
    assert_eq!(renamed["name"], "Movies");
    assert_eq!(renamed["description"], shelf["description"]);
    assert_eq!(renamed["json_schema"], shelf["json_schema"]);
    let (before, after) = (&shelf["metadata"], &renamed["metadata"]);
    assert_eq!(after["created_at"], before["created_at"]);
    assert!(time(&after["updated_at"]) > time(&before["updated_at"]));

    let mut schema = movies_schema();
    schema["properties"]["watched"] = json!({ "type": "boolean" });
    let updated = ok(
        &client,
        "update_shelf",
        json!({ "id": id, "json_schema": schema, "description": "All movies" }),
    )
    .await;
    assert_eq!(updated["name"], "Movies");
    assert_eq!(updated["description"], "All movies");
    assert_eq!(updated["json_schema"], schema);
    assert_eq!(ok(&client, "get_shelf", json!({ "id": id })).await, updated);

    // Nothing to change (`null` counts as left out).
    let nothing = "Nothing to change: give a new name, description or json_schema.";
    assert_eq!(
        refused(&client, "update_shelf", json!({ "id": id })).await,
        nothing
    );
    assert_eq!(
        refused(&client, "update_shelf", json!({ "id": id, "name": null })).await,
        nothing
    );
    // A misspelled parameter is refused, not ignored, and the AI is told
    // which one.
    let misspelled = json!({ "id": id, "title": "Films" });
    let message = refused(&client, "update_shelf", misspelled).await;
    assert!(message.contains("unknown field `title`"), "{message}");
}

/// An archived shelf leaves the list of shelves and is read-only, until it is
/// unarchived.
#[sqlx::test(migrations = false)]
async fn archived_shelves_are_read_only_until_unarchived(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create(&client, "Movies").await;
    let id = shelf["id"].as_str().unwrap();
    let rename = json!({ "id": id, "name": "Films" });

    let archived = ok(&client, "archive_shelf", json!({ "id": id })).await;
    let archived_at = &archived["metadata"]["archived_at"];
    assert!(time(archived_at) >= time(&shelf["metadata"]["created_at"]));
    let mut expected = summary(&shelf);
    expected["metadata"]["archived_at"] = archived_at.clone();
    assert_eq!(archived, expected);

    assert_eq!(
        ok(&client, "list_shelves", json!({})).await,
        json!({ "shelves": [], "next_cursor": null })
    );
    assert_eq!(
        ok(&client, "list_archived_shelves", json!({})).await,
        json!({ "shelves": [archived], "next_cursor": null })
    );
    let read = ok(&client, "get_shelf", json!({ "id": id })).await;
    assert_eq!(read["metadata"]["archived_at"], *archived_at);
    assert_eq!(
        refused(&client, "update_shelf", rename.clone()).await,
        format!("Shelf {id} is archived, so it can't be changed: unarchive it first.")
    );
    // Archiving again (e.g. a retried call) changes nothing.
    assert_eq!(
        ok(&client, "archive_shelf", json!({ "id": id })).await,
        archived
    );

    let unarchived = ok(&client, "unarchive_shelf", json!({ "id": id })).await;
    assert_eq!(unarchived, summary(&shelf));
    assert_eq!(
        ok(&client, "list_shelves", json!({})).await,
        json!({ "shelves": [unarchived], "next_cursor": null })
    );
    // Unarchiving an active shelf changes nothing either.
    assert_eq!(
        ok(&client, "unarchive_shelf", json!({ "id": id })).await,
        unarchived
    );
    assert_eq!(ok(&client, "update_shelf", rename).await["name"], "Films");
}

/// What the tools refuse to store, and why, in words the AI can act on.
#[sqlx::test(migrations = false)]
async fn invalid_shelves_are_refused(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let valid = json!({ "name": "Movies", "description": "", "json_schema": movies_schema() });
    let with = |field: &str, value: Value| {
        let mut arguments = valid.clone();
        arguments[field] = value;
        arguments
    };
    let not_a_schema = "The json_schema is not a valid JSON Schema: ";
    let not_an_object = r#"The json_schema must describe an object, each item being one: its root needs "type": "object"."#;

    let cases = [
        (with("name", json!(" \n ")), "The name can't be empty."),
        (
            with("name", json!("a".repeat(201))),
            "The name is too long: 201 characters, the maximum is 200.",
        ),
        (
            with("description", json!("é".repeat(2001))),
            "The description is too long: 2001 characters, the maximum is 2000.",
        ),
        (
            with("json_schema", json!({ "type": "array" })),
            not_an_object,
        ),
        (
            with("json_schema", json!({ "properties": {} })),
            not_an_object,
        ),
        (
            with(
                "json_schema",
                json!({ "type": "object", "description": "a".repeat(64 * 1024) }),
            ),
            "The json_schema is too large: 65570 bytes of JSON, the maximum is 65536.",
        ),
        (
            with(
                "json_schema",
                json!({ "type": "object", "properties": { "title": { "type": "text" } } }),
            ),
            not_a_schema,
        ),
        // Never fetched: the server must not request URLs chosen by users.
        (
            with(
                "json_schema",
                json!({ "type": "object", "properties": {
                    "title": { "$ref": "https://example.com/title.json" },
                } }),
            ),
            not_a_schema,
        ),
        // Look-arounds need a backtracking regex engine, which an item could
        // keep busy for ages.
        (
            with(
                "json_schema",
                json!({ "type": "object", "properties": {
                    "title": { "type": "string", "pattern": "^(?!draft)" },
                } }),
            ),
            not_a_schema,
        ),
    ];
    for (arguments, expected) in cases {
        let message = refused(&client, "create_shelf", arguments.clone()).await;
        assert!(message.starts_with(expected), "{arguments}: {message}");
    }
    // The message says where the schema is wrong (the rest of it is the
    // validator's own wording).
    let wrong_type = json!({ "type": "object", "properties": { "title": { "type": "text" } } });
    let message = refused(&client, "create_shelf", with("json_schema", wrong_type)).await;
    assert!(
        message.ends_with(" (at /properties/title/type)."),
        "{message}"
    );
    assert_eq!(count(&db, "SELECT count(*) FROM shelves").await, 0);

    // The same rules apply to updates.
    let shelf = create(&client, "Movies").await;
    let update = json!({ "id": shelf["id"], "json_schema": { "type": "array" } });
    assert_eq!(
        refused(&client, "update_shelf", update).await,
        not_an_object
    );
    let update = json!({ "id": shelf["id"], "description": "a".repeat(2001) });
    assert!(
        refused(&client, "update_shelf", update)
            .await
            .starts_with("The description is too long")
    );
    assert_eq!(
        ok(&client, "get_shelf", json!({ "id": shelf["id"] })).await,
        shelf
    );
}

/// A user's shelves are theirs alone: to anyone else, they don't exist.
#[sqlx::test(migrations = false)]
async fn users_only_reach_their_own_shelves(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let alice = server.connect_as(&provider, "alice").await;
    let bob = server.connect_as(&provider, "bob").await;
    let shelf = create(&alice, "Movies").await;
    let id = shelf["id"].as_str().unwrap();
    let not_found = format!("No shelf with id {id}.");

    assert_eq!(
        ok(&bob, "list_shelves", json!({})).await,
        json!({ "shelves": [], "next_cursor": null })
    );
    for (tool, arguments) in [
        ("get_shelf", json!({ "id": id })),
        ("update_shelf", json!({ "id": id, "name": "Mine" })),
        ("archive_shelf", json!({ "id": id })),
        ("unarchive_shelf", json!({ "id": id })),
    ] {
        assert_eq!(refused(&bob, tool, arguments).await, not_found, "{tool}");
    }
    assert_eq!(ok(&alice, "get_shelf", json!({ "id": id })).await, shelf);
    let unknown = uuid::Uuid::nil();
    assert_eq!(
        refused(&alice, "get_shelf", json!({ "id": unknown })).await,
        format!("No shelf with id {unknown}.")
    );
}

/// AI apps send several requests at once: updates of different fields of a
/// shelf, sent together, each keep what the others changed.
#[sqlx::test(migrations = false)]
async fn concurrent_updates_keep_each_others_changes(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create(&client, "Movies").await;
    let id = shelf["id"].as_str().unwrap();

    for round in 0..10 {
        let name = format!("Movies {round}");
        let description = format!("Round {round}");
        let mut calls = tokio::task::JoinSet::new();
        for arguments in [
            json!({ "id": id, "name": name }),
            json!({ "id": id, "description": description }),
        ] {
            let peer = client.peer().clone();
            calls.spawn(async move { call(&peer, "update_shelf", arguments).await });
        }
        for result in calls.join_all().await {
            assert_eq!(result.is_error, Some(false));
        }
        let read = ok(&client, "get_shelf", json!({ "id": id })).await;
        assert_eq!(read["name"], name.as_str());
        assert_eq!(read["description"], description.as_str());
    }
}

/// When the database is down, shelf tools say so to the AI (a tool error),
/// like `hello_me` (see `mcp.rs`).
#[sqlx::test(migrations = false)]
async fn database_outage_is_reported_by_shelf_tools(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    create(&client, "Movies").await;
    delete_database(&db).await;

    assert_eq!(
        refused(&client, "list_shelves", json!({})).await,
        "MyShelf's storage is unavailable right now, try again later."
    );
}
