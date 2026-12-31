//! End-to-end tests of the item tools (`create_item`, `update_item`,
//! `archive_item`, `unarchive_item`, `search_items`, `list_archived_items`,
//! `get_item`): a logged-in MCP client calls them over HTTP, like an AI app.

use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{Peer, RoleClient};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::provider::FakeProvider;
use crate::support::{TestServer, count, delete_database, text};

const ITEM_TOOLS: [&str; 7] = [
    "create_item",
    "update_item",
    "archive_item",
    "unarchive_item",
    "search_items",
    "list_archived_items",
    "get_item",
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

/// The schema of user story 1 (specs.md): a movie needs a title.
fn movies_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "watched": { "type": "boolean" },
        },
        "required": ["title"],
    })
}

/// Creates a shelf, which must succeed, and returns it.
async fn create_shelf(peer: &Peer<RoleClient>, name: &str) -> Value {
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

/// Creates an item in `shelf`, which must succeed, and returns it.
async fn create_item(peer: &Peer<RoleClient>, shelf: &Value, name: &str) -> Value {
    ok(
        peer,
        "create_item",
        json!({
            "shelf_id": shelf["id"],
            "name": name,
            "json_content": { "title": name },
        }),
    )
    .await
}

/// The item as `list_archived_items` shows it: without its content.
fn summary(item: &Value) -> Value {
    let mut summary = item.clone();
    summary.as_object_mut().unwrap().remove("json_content");
    summary
}

/// The ids of a page's items, in order.
fn item_ids(page: &Value) -> Vec<Value> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].clone())
        .collect()
}

/// A timestamp of a tool result (RFC 3339 text), to compare with another.
fn time(value: &Value) -> OffsetDateTime {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("not a time: {value}"));
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

/// The item steps of user story 1 (specs.md): add a movie, find it again by
/// searching, read it back.
#[sqlx::test(migrations = false)]
async fn created_items_can_be_searched_and_read(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;

    // Every item tool declares the shape of its result, for apps built on it.
    let tools = client.list_all_tools().await.unwrap();
    for name in ITEM_TOOLS {
        let tool = tools.iter().find(|t| t.name == name);
        assert!(
            tool.is_some_and(|t| t.output_schema.is_some()),
            "{name}: {tools:?}"
        );
    }

    let shelf = create_shelf(&client, "Movies").await;
    let item = ok(
        &client,
        "create_item",
        json!({
            "shelf_id": shelf["id"],
            "name": "  Love Actually ",
            "json_content": { "title": "Love Actually", "watched": true },
        }),
    )
    .await;
    let id = item["id"].as_str().unwrap();
    assert_eq!(item["name"], "Love Actually", "trimmed");
    assert_eq!(item["shelf_id"], shelf["id"]);
    assert_eq!(
        item["json_content"],
        json!({ "title": "Love Actually", "watched": true })
    );
    let metadata = &item["metadata"];
    assert_eq!(metadata["updated_at"], metadata["created_at"]);
    assert_eq!(metadata["archived_at"], Value::Null);

    assert_eq!(ok(&client, "get_item", json!({ "id": id })).await, item);

    // Search: case-insensitive substring, with the content.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf["id"], "search_query": "love", "with_content": true }),
    )
    .await;
    assert_eq!(
        found,
        json!({ "items": [item.clone()], "next_cursor": null })
    );
    // Without the content: names only, `json_content` is omitted.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf["id"], "search_query": "love", "with_content": false }),
    )
    .await;
    assert_eq!(
        found,
        json!({ "items": [summary(&item)], "next_cursor": null })
    );
    // No match, and no archived items yet.
    assert_eq!(
        ok(
            &client,
            "search_items",
            json!({ "shelf_id": shelf["id"], "search_query": "star wars" }),
        )
        .await,
        json!({ "items": [], "next_cursor": null })
    );
    assert_eq!(
        ok(
            &client,
            "list_archived_items",
            json!({ "shelf_id": shelf["id"] }),
        )
        .await,
        json!({ "items": [], "next_cursor": null })
    );
}

/// Search is a plain substring search: `%` and `_` mean themselves, not
/// wildcards; results are ordered by `sort`, most recently updated first by
/// default, and limited by `limit`.
#[sqlx::test(migrations = false)]
async fn search_is_a_plain_substring_search(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;

    let first = create_item(&client, &shelf, "100% wool").await;
    let second = create_item(&client, &shelf, "100 percent cotton").await;
    let third = create_item(&client, &shelf, "Love Actually").await;

    // `%` is not a wildcard: only the first item contains "100%".
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf["id"], "search_query": "100%" }),
    )
    .await;
    assert_eq!(item_ids(&found), vec![first["id"].clone()]);
    // An empty query matches everything, most recently updated first (the
    // default order): never updated, the items follow their creation order,
    // newest first.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf["id"], "search_query": "" }),
    )
    .await;
    assert_eq!(
        item_ids(&found),
        vec![
            third["id"].clone(),
            second["id"].clone(),
            first["id"].clone()
        ]
    );
    // `limit` caps the results, keeping the first of the order.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf["id"], "search_query": "", "limit": 2 }),
    )
    .await;
    assert_eq!(
        item_ids(&found),
        vec![third["id"].clone(), second["id"].clone()]
    );
    // The next cursor is an opaque string, not an item id.
    assert!(found["next_cursor"].is_string());
}

/// Lists come one page at a time: `limit` items per call, and `next_cursor`
/// to pass as `cursor` for the following page, until it is `null`. Without a
/// `search_query`, `search_items` lists every active item.
#[sqlx::test(migrations = false)]
async fn lists_are_paginated_with_a_cursor(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let shelf_id = shelf["id"].clone();

    let mut ids = Vec::new();
    for name in ["A", "B", "C", "D", "E"] {
        ids.push(create_item(&client, &shelf, name).await["id"].clone());
    }

    // No query: every active item, most recently updated first (the default
    // order; never updated, the items follow their creation order, newest
    // first), in pages of 2, 2 and 1. The cursor is opaque: pass it back
    // unchanged.
    let page1 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2 }),
    )
    .await;
    assert_eq!(item_ids(&page1), vec![ids[4].clone(), ids[3].clone()]);
    assert!(page1["next_cursor"].is_string());
    let default_page1_cursor = page1["next_cursor"].clone();
    let page2 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page2), vec![ids[2].clone(), ids[1].clone()]);
    assert!(page2["next_cursor"].is_string());
    let page3 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "cursor": page2["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page3), vec![ids[0].clone()]);
    assert_eq!(page3["next_cursor"], Value::Null);

    // The same pages, oldest created first.
    let page1 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "sort": "created_at_asc" }),
    )
    .await;
    assert_eq!(item_ids(&page1), ids[0..2].to_vec());
    let page2 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "sort": "created_at_asc", "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page2), ids[2..4].to_vec());
    let page3 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "sort": "created_at_asc", "cursor": page2["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page3), ids[4..5].to_vec());
    assert_eq!(page3["next_cursor"], Value::Null);

    // A page boundary is stable: archiving an item of the first page neither
    // skips nor repeats items of the following pages (archiving leaves
    // `updated_at` alone).
    ok(&client, "archive_item", json!({ "id": ids[4] })).await;
    let page2 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 2, "cursor": default_page1_cursor }),
    )
    .await;
    assert_eq!(item_ids(&page2), vec![ids[2].clone(), ids[1].clone()]);

    // The archived list pages the same way, oldest first, its cursor being
    // the id of the page's last item.
    for id in &ids[..4] {
        ok(&client, "archive_item", json!({ "id": id })).await;
    }
    let page1 = ok(
        &client,
        "list_archived_items",
        json!({ "shelf_id": shelf_id, "limit": 3 }),
    )
    .await;
    assert_eq!(item_ids(&page1), ids[0..3].to_vec());
    assert_eq!(page1["next_cursor"], ids[2]);
    let page2 = ok(
        &client,
        "list_archived_items",
        json!({ "shelf_id": shelf_id, "limit": 3, "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page2), ids[3..5].to_vec());
    assert_eq!(page2["next_cursor"], Value::Null);
}

/// `sort` orders the results by creation or update date, ascending or
/// descending; the default is most recently updated first. A cursor only
/// works with the sort that produced it.
#[sqlx::test(migrations = false)]
async fn search_sorts_by_creation_or_update_date(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let shelf_id = shelf["id"].clone();

    let a = create_item(&client, &shelf, "A").await;
    let b = create_item(&client, &shelf, "B").await;
    let c = create_item(&client, &shelf, "C").await;
    // Bump A's `updated_at` above C's.
    ok(
        &client,
        "update_item",
        json!({ "id": a["id"], "name": "A2" }),
    )
    .await;

    // Default, and `updated_at_desc` explicitly: A (just updated), then C, B.
    for arguments in [
        json!({ "shelf_id": shelf_id }),
        json!({ "shelf_id": shelf_id, "sort": "updated_at_desc" }),
    ] {
        let found = ok(&client, "search_items", arguments).await;
        assert_eq!(
            item_ids(&found),
            vec![a["id"].clone(), c["id"].clone(), b["id"].clone()]
        );
    }
    // `updated_at_asc`: B, C, A.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "sort": "updated_at_asc" }),
    )
    .await;
    assert_eq!(
        item_ids(&found),
        vec![b["id"].clone(), c["id"].clone(), a["id"].clone()]
    );
    // `created_at_asc`: A, B, C; `created_at_desc`: C, B, A.
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "sort": "created_at_asc" }),
    )
    .await;
    assert_eq!(
        item_ids(&found),
        vec![a["id"].clone(), b["id"].clone(), c["id"].clone()]
    );
    let found = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "sort": "created_at_desc" }),
    )
    .await;
    assert_eq!(
        item_ids(&found),
        vec![c["id"].clone(), b["id"].clone(), a["id"].clone()]
    );

    // A cursor pages with the sort that produced it...
    let page1 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 1, "sort": "created_at_asc" }),
    )
    .await;
    assert_eq!(item_ids(&page1), vec![a["id"].clone()]);
    let page2 = ok(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 1, "sort": "created_at_asc", "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(item_ids(&page2), vec![b["id"].clone()]);
    // ...and is refused with another sort.
    let message = refused(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 1, "sort": "updated_at_desc", "cursor": page1["next_cursor"] }),
    )
    .await;
    assert_eq!(
        message,
        "The cursor was returned for a different sort: pass the same sort as the call that returned it."
    );
}

/// An update changes only what it is given, and a new content is checked
/// against the shelf's schema.
#[sqlx::test(migrations = false)]
async fn updates_change_only_what_is_given(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let item = create_item(&client, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();

    let renamed = ok(
        &client,
        "update_item",
        json!({ "id": id, "name": "Love Actually (2003)" }),
    )
    .await;
    assert_eq!(renamed["name"], "Love Actually (2003)");
    assert_eq!(renamed["json_content"], item["json_content"]);
    let (before, after) = (&item["metadata"], &renamed["metadata"]);
    assert_eq!(after["created_at"], before["created_at"]);
    assert!(time(&after["updated_at"]) > time(&before["updated_at"]));

    let recontented = ok(
        &client,
        "update_item",
        json!({ "id": id, "json_content": { "title": "Love Actually", "watched": true } }),
    )
    .await;
    assert_eq!(recontented["name"], "Love Actually (2003)");
    assert_eq!(
        recontented["json_content"],
        json!({ "title": "Love Actually", "watched": true })
    );
    assert_eq!(
        ok(&client, "get_item", json!({ "id": id })).await,
        recontented
    );

    // Nothing to change (`null` counts as left out).
    let nothing = "Nothing to change: give a new name or json_content.";
    assert_eq!(
        refused(&client, "update_item", json!({ "id": id })).await,
        nothing
    );
    assert_eq!(
        refused(&client, "update_item", json!({ "id": id, "name": null })).await,
        nothing
    );
    // A misspelled parameter is refused, not ignored, and the AI is told
    // which one.
    let misspelled = json!({ "id": id, "title": "Films" });
    let message = refused(&client, "update_item", misspelled).await;
    assert!(message.contains("unknown field `title`"), "{message}");

    // A content that breaks the shelf's schema is refused, and changes
    // nothing.
    let message = refused(
        &client,
        "update_item",
        json!({ "id": id, "json_content": { "watched": true } }),
    )
    .await;
    assert!(
        message.starts_with("The json_content doesn't follow the shelf's json_schema: "),
        "{message}"
    );
    assert_eq!(
        ok(&client, "get_item", json!({ "id": id })).await,
        recontented
    );
}

/// An archived item leaves search results and is read-only, until it is
/// unarchived.
#[sqlx::test(migrations = false)]
async fn archived_items_are_read_only_until_unarchived(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let item = create_item(&client, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();
    let rename = json!({ "id": id, "name": "Films" });

    let archived = ok(&client, "archive_item", json!({ "id": id })).await;
    let archived_at = &archived["metadata"]["archived_at"];
    assert!(time(archived_at) >= time(&item["metadata"]["created_at"]));
    let mut expected = summary(&item);
    expected["metadata"]["archived_at"] = archived_at.clone();
    assert_eq!(archived, expected);

    // Out of search results, in the archived list, still readable.
    assert_eq!(
        ok(
            &client,
            "search_items",
            json!({ "shelf_id": shelf["id"], "search_query": "" }),
        )
        .await,
        json!({ "items": [], "next_cursor": null })
    );
    assert_eq!(
        ok(
            &client,
            "list_archived_items",
            json!({ "shelf_id": shelf["id"] }),
        )
        .await,
        json!({ "items": [archived.clone()], "next_cursor": null })
    );
    let read = ok(&client, "get_item", json!({ "id": id })).await;
    assert_eq!(read["metadata"]["archived_at"], *archived_at);
    assert_eq!(
        refused(&client, "update_item", rename.clone()).await,
        format!("Item {id} is archived, so it can't be changed: unarchive it first.")
    );
    // Archiving again (e.g. a retried call) changes nothing.
    assert_eq!(
        ok(&client, "archive_item", json!({ "id": id })).await,
        archived
    );

    let unarchived = ok(&client, "unarchive_item", json!({ "id": id })).await;
    assert_eq!(unarchived, summary(&item));
    assert_eq!(
        ok(
            &client,
            "list_archived_items",
            json!({ "shelf_id": shelf["id"] }),
        )
        .await,
        json!({ "items": [], "next_cursor": null })
    );
    // Unarchiving an active item changes nothing either.
    assert_eq!(
        ok(&client, "unarchive_item", json!({ "id": id })).await,
        unarchived
    );
    assert_eq!(ok(&client, "update_item", rename).await["name"], "Films");
}

/// An archived shelf freezes its items: no creating, changing or searching,
/// but reading and listing archived items still work.
#[sqlx::test(migrations = false)]
async fn archived_shelves_freeze_their_items(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let shelf_id = shelf["id"].as_str().unwrap();
    let item = create_item(&client, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();

    ok(&client, "archive_shelf", json!({ "id": shelf_id })).await;
    let shelf_archived =
        format!("Shelf {shelf_id} is archived, so it can't be changed: unarchive it first.");

    assert_eq!(
        refused(
            &client,
            "create_item",
            json!({
                "shelf_id": shelf_id,
                "name": "Star Wars",
                "json_content": { "title": "Star Wars" },
            }),
        )
        .await,
        shelf_archived
    );
    assert_eq!(
        refused(&client, "update_item", json!({ "id": id, "name": "Films" })).await,
        shelf_archived
    );
    assert_eq!(
        refused(
            &client,
            "search_items",
            json!({ "shelf_id": shelf_id, "search_query": "" }),
        )
        .await,
        shelf_archived
    );
    // The same with the content read, which searches by another query.
    assert_eq!(
        refused(
            &client,
            "search_items",
            json!({ "shelf_id": shelf_id, "search_query": "", "with_content": true }),
        )
        .await,
        shelf_archived
    );
    // Reading still works, archived items stay listed.
    assert_eq!(ok(&client, "get_item", json!({ "id": id })).await, item);
    assert_eq!(
        ok(
            &client,
            "list_archived_items",
            json!({ "shelf_id": shelf_id }),
        )
        .await,
        json!({ "items": [], "next_cursor": null })
    );

    ok(&client, "unarchive_shelf", json!({ "id": shelf_id })).await;
    assert_eq!(
        ok(
            &client,
            "create_item",
            json!({
                "shelf_id": shelf_id,
                "name": "Star Wars",
                "json_content": { "title": "Star Wars" },
            }),
        )
        .await["name"],
        "Star Wars"
    );
}

/// What the tools refuse to store, and why, in words the AI can act on.
#[sqlx::test(migrations = false)]
async fn invalid_items_are_refused(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let shelf_id = shelf["id"].as_str().unwrap();
    let valid = json!({
        "shelf_id": shelf_id,
        "name": "Love Actually",
        "json_content": { "title": "Love Actually" },
    });
    let with = |field: &str, value: Value| {
        let mut arguments = valid.clone();
        arguments[field] = value;
        arguments
    };

    let cases = [
        (with("name", json!(" \n ")), "The name can't be empty."),
        (
            with("name", json!("a".repeat(201))),
            "The name is too long: 201 characters, the maximum is 200.",
        ),
        (
            with("json_content", json!({ "title": 42 })),
            "The json_content doesn't follow the shelf's json_schema: ",
        ),
        (
            with("json_content", json!({ "watched": true })),
            "The json_content doesn't follow the shelf's json_schema: ",
        ),
        (
            with("json_content", json!({ "title": "a".repeat(1024 * 1024) })),
            "The json_content is too large: ",
        ),
    ];
    for (arguments, expected) in cases {
        let message = refused(&client, "create_item", arguments.clone()).await;
        assert!(message.starts_with(expected), "{arguments}: {message}");
    }
    // A shelf that doesn't exist (or is someone else's).
    let unknown = uuid::Uuid::nil();
    assert_eq!(
        refused(&client, "create_item", with("shelf_id", json!(unknown))).await,
        format!("No shelf with id {unknown}.")
    );
    assert_eq!(count(&db, "SELECT count(*) FROM items").await, 0);

    // The same rules apply to updates.
    let item = create_item(&client, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();
    let message = refused(
        &client,
        "update_item",
        json!({ "id": id, "json_content": { "title": 42 } }),
    )
    .await;
    assert!(
        message.starts_with("The json_content doesn't follow the shelf's json_schema: "),
        "{message}"
    );
    let message = refused(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 201 }),
    )
    .await;
    assert_eq!(message, "The limit is too large: 201, the maximum is 200.");
    let message = refused(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "limit": 0 }),
    )
    .await;
    assert_eq!(message, "The limit must be at least 1.");
    // A cursor that isn't one, and a sort that doesn't exist.
    let message = refused(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "cursor": "garbage" }),
    )
    .await;
    assert_eq!(
        message,
        "The cursor is invalid: pass the next_cursor of a previous search_items call, unchanged."
    );
    let message = refused(
        &client,
        "search_items",
        json!({ "shelf_id": shelf_id, "sort": "newest" }),
    )
    .await;
    assert!(message.contains("unknown variant `newest`"), "{message}");
    assert_eq!(ok(&client, "get_item", json!({ "id": id })).await, item);
}

/// A user's items are theirs alone: to anyone else, they don't exist.
#[sqlx::test(migrations = false)]
async fn users_only_reach_their_own_items(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let alice = server.connect_as(&provider, "alice").await;
    let bob = server.connect_as(&provider, "bob").await;
    let shelf = create_shelf(&alice, "Movies").await;
    let shelf_id = shelf["id"].as_str().unwrap();
    let item = create_item(&alice, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();
    let not_found = format!("No item with id {id}.");
    let no_shelf = format!("No shelf with id {shelf_id}.");

    for (tool, arguments) in [
        ("get_item", json!({ "id": id })),
        ("update_item", json!({ "id": id, "name": "Mine" })),
        ("archive_item", json!({ "id": id })),
        ("unarchive_item", json!({ "id": id })),
    ] {
        assert_eq!(refused(&bob, tool, arguments).await, not_found, "{tool}");
    }
    assert_eq!(
        refused(
            &bob,
            "create_item",
            json!({
                "shelf_id": shelf_id,
                "name": "Star Wars",
                "json_content": { "title": "Star Wars" },
            }),
        )
        .await,
        no_shelf
    );
    assert_eq!(
        refused(
            &bob,
            "search_items",
            json!({ "shelf_id": shelf_id, "search_query": "" }),
        )
        .await,
        no_shelf
    );
    assert_eq!(
        refused(&bob, "list_archived_items", json!({ "shelf_id": shelf_id }),).await,
        no_shelf
    );
    assert_eq!(ok(&alice, "get_item", json!({ "id": id })).await, item);
    let unknown = uuid::Uuid::nil();
    assert_eq!(
        refused(&alice, "get_item", json!({ "id": unknown })).await,
        format!("No item with id {unknown}.")
    );
}

/// AI apps send several requests at once: updates of different fields of an
/// item, sent together, each keep what the others changed.
#[sqlx::test(migrations = false)]
async fn concurrent_updates_keep_each_others_changes(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    let item = create_item(&client, &shelf, "Love Actually").await;
    let id = item["id"].as_str().unwrap();

    for round in 0..10 {
        let name = format!("Movie {round}");
        let title = format!("Title {round}");
        let mut calls = tokio::task::JoinSet::new();
        for arguments in [
            json!({ "id": id, "name": name }),
            json!({ "id": id, "json_content": { "title": title } }),
        ] {
            let peer = client.peer().clone();
            calls.spawn(async move { call(&peer, "update_item", arguments).await });
        }
        for result in calls.join_all().await {
            assert_eq!(result.is_error, Some(false));
        }
        let read = ok(&client, "get_item", json!({ "id": id })).await;
        assert_eq!(read["name"], name.as_str());
        assert_eq!(read["json_content"]["title"], title.as_str());
    }
}

/// When the database is down, item tools say so to the AI (a tool error),
/// like `hello_me` (see `mcp.rs`).
#[sqlx::test(migrations = false)]
async fn database_outage_is_reported_by_item_tools(db: PgPool) {
    let provider = FakeProvider::start().await;
    let server = TestServer::start(&provider, &db).await;
    let client = server.connect(&provider).await;
    let shelf = create_shelf(&client, "Movies").await;
    create_item(&client, &shelf, "Love Actually").await;
    delete_database(&db).await;

    assert_eq!(
        refused(
            &client,
            "search_items",
            json!({ "shelf_id": shelf["id"], "search_query": "" }),
        )
        .await,
        "MyShelf's storage is unavailable right now, try again later."
    );
}
