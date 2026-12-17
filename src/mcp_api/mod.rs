// The MyShelf MCP server: the type that holds our tools and its tool router.
//
// Tools only translate between MCP and the core (`core/`, the business
// logic): they take the parameters the AI sends, call the core, and turn its
// answer into what the AI reads. Their parameter and result types live in the
// submodules (`shelf.rs`, `item.rs`, `utils.rs`), not in the core, because
// their doc comments are written for the AI: rmcp sends them as descriptions
// in the tools' JSON Schemas.
//
// The `#[tool_router]` macro must be on a single `impl` block containing every
// `#[tool]` method (it generates the dispatch table from that block), so all
// tools are declared here and delegate to the types in the submodules.

mod item;
mod shelf;
mod utils;

// `tool` and `tool_router` are *macros* (code that writes code at compile time).
// They save us from hand-writing the MCP plumbing (tool listing, JSON schemas,
// request dispatch).
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};

use crate::auth::AuthUser;
use crate::core::{Core, items, shelves};

use item::{
    CreateItem, GetItem, Item, ItemId, ItemList, ItemSearchList, ItemSummary, ListArchivedItems,
    SearchItems, UpdateItem,
};
use shelf::{CreateShelf, Shelf, ShelfId, ShelfList, ShelfSummary, UpdateShelf};
use utils::tool_error;

// `#[derive(Clone)]` auto-generates a `.clone()` method. The MCP service creates a
// fresh server handler per request (see the closure in `mcp_service`, `lib.rs`), and the macros
// require the type to be cloneable.
#[derive(Clone)]
// This is the type that *is* our MCP server; its `#[tool]` methods become MCP tools.
pub struct MyShelf {
    core: Core,
}

// `#[tool_router]` is applied to an `impl` block (where methods are defined). It
// scans the methods marked `#[tool]` and generates a router mapping tool names to
// methods.
// Every tool is behind login: the login middleware (`Auth::protect` in
// `auth.rs`) has already checked the access token.
#[tool_router]
// Clippy pedantic warns when an argument is taken by value but only read
// (`user`). The macros need tools to take it by value, so we silence the
// warning for the whole block. (On a tool itself, an attribute must go above
// its `///` comment: rmcp drops the description if another attribute comes
// after it.)
#[allow(clippy::needless_pass_by_value)]
impl MyShelf {
    pub fn new(core: Core) -> Self {
        Self { core }
    }

    // `///` is a *doc comment*. rmcp reuses it as the tool's description, which
    // is sent to the AI client so it knows WHEN to call this tool. So write
    // these for the model, not just for humans.
    /// Greet the logged-in user, confirming `MyShelf` knows who they are.
    // Marks this method as an MCP tool. The tool name defaults to the function
    // name (`hello_me`).
    #[tool]
    // `async fn`: it waits on the database. `&self` = borrow the instance
    // read-only (no ownership taken). `user: AuthUser`: rmcp fills this
    // parameter from the request (see `FromContextPart` in `auth.rs`), it is not
    // an argument the AI sends. rmcp turns the `Result` into an MCP text
    // response: `Err` marks it as a tool error (`is_error`), which the AI reads,
    // as opposed to a protocol error.
    async fn hello_me(&self, user: AuthUser) -> Result<String, String> {
        // The first call of a new user creates their MyShelf account.
        let user_id = self
            .core
            .get_or_create_user(&user)
            .await
            .map_err(tool_error)?;
        // `format!` builds an owned `String`, filling each `{}` with the next
        // argument (or the variable named inside the braces).
        Ok(format!(
            "Hello, {}! You are logged in to MyShelf as user {user_id} (identity provider: {}).",
            user.subject, user.issuer
        ))
    }

    // The shelf tools return `Json<...>`: a *structured* result, which rmcp
    // sends both as JSON (`structuredContent`) and as text, and whose JSON
    // Schema it advertises in the tool list (`outputSchema`), so that apps
    // built on MyShelf can rely on its shape. `Parameters<...>`: the arguments
    // the AI sends, whose JSON Schema rmcp advertises too.

    /// Create a shelf: a collection of items sharing the same structure, e.g.
    /// "Movies", "Books to read", "Business ideas". Before creating one, agree
    /// with the user on the information to store for each item (e.g. for a
    /// movie: title, IMDB link, watched or not): it makes the shelf's
    /// `json_schema`. Returns the new shelf.
    #[tool]
    async fn create_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<CreateShelf>,
    ) -> Result<Json<Shelf>, String> {
        let new = shelves::NewShelf {
            name: params.name,
            description: params.description,
            json_schema: params.json_schema,
        };
        let shelf = self
            .core
            .create_shelf(&user, new)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Change a shelf's name, description and/or item schema (`json_schema`).
    /// Give only what changes: the rest is kept. Archived shelves can't be
    /// changed. Returns the updated shelf.
    #[tool]
    async fn update_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<UpdateShelf>,
    ) -> Result<Json<Shelf>, String> {
        let changes = shelves::ShelfChanges {
            name: params.name,
            description: params.description,
            json_schema: params.json_schema,
        };
        let shelf = self
            .core
            .update_shelf(&user, params.id, changes)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Archive a shelf the user no longer uses: it leaves `list_shelves` and
    /// becomes read-only. Nothing is deleted: `unarchive_shelf` restores it.
    #[tool]
    async fn archive_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<ShelfSummary>, String> {
        let shelf = self
            .core
            .archive_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Unarchive a shelf (see `list_archived_shelves`): it is back in
    /// `list_shelves` and can be changed again.
    #[tool]
    async fn unarchive_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<ShelfSummary>, String> {
        let shelf = self
            .core
            .unarchive_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// List the user's shelves, oldest first, without their schemas. Use it to
    /// find the shelf the user is talking about. Archived shelves are not
    /// included (see `list_archived_shelves`).
    #[tool]
    async fn list_shelves(&self, user: AuthUser) -> Result<Json<ShelfList>, String> {
        self.list(&user, false).await
    }

    /// List the user's archived shelves, oldest first, without their schemas.
    #[tool]
    async fn list_archived_shelves(&self, user: AuthUser) -> Result<Json<ShelfList>, String> {
        self.list(&user, true).await
    }

    /// Get a shelf, with its `json_schema`: the structure of its items. Works on
    /// archived shelves too.
    #[tool]
    async fn get_shelf(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ShelfId>,
    ) -> Result<Json<Shelf>, String> {
        let shelf = self
            .core
            .get_shelf(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(shelf.into()))
    }

    /// Create an item in a shelf: one record following the shelf's
    /// `json_schema`, e.g. a movie in "Movies". The `json_content` must
    /// validate against the shelf's schema. Returns the new item.
    #[tool]
    async fn create_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<CreateItem>,
    ) -> Result<Json<Item>, String> {
        let new = items::NewItem {
            shelf_id: params.shelf_id,
            title: params.title,
            json_content: params.json_content,
        };
        let item = self
            .core
            .create_item(&user, new)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Change an item's title and/or content (`json_content`). Give only what
    /// changes: the rest is kept. Archived items can't be changed. Returns the
    /// updated item.
    #[tool]
    async fn update_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<UpdateItem>,
    ) -> Result<Json<Item>, String> {
        let changes = items::ItemChanges {
            title: params.title,
            json_content: params.json_content,
        };
        let item = self
            .core
            .update_item(&user, params.id, changes)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Archive an item: it leaves search results and becomes read-only. Nothing
    /// is deleted: `unarchive_item` restores it.
    #[tool]
    async fn archive_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ItemId>,
    ) -> Result<Json<ItemSummary>, String> {
        let item = self
            .core
            .archive_item(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Unarchive an item (see `list_archived_items`): it is back in search
    /// results and can be changed again.
    #[tool]
    async fn unarchive_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ItemId>,
    ) -> Result<Json<ItemSummary>, String> {
        let item = self
            .core
            .unarchive_item(&user, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    /// Search the active items of a shelf by title (case-insensitive
    /// substring). Returns matching items, oldest first. Set `with_content`
    /// to include each item's `json_content`; leave it out for titles only.
    #[tool]
    async fn search_items(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<SearchItems>,
    ) -> Result<Json<ItemSearchList>, String> {
        let search = items::ItemSearch {
            shelf_id: params.shelf_id,
            search_query: params.search_query,
            max_results: params.max_results,
            with_content: params.with_content.unwrap_or(false),
        };
        let results = self
            .core
            .search_items(&user, search)
            .await
            .map_err(tool_error)?;
        Ok(Json(ItemSearchList {
            items: results.items.into_iter().map(Item::from).collect(),
        }))
    }

    /// List the archived items of a shelf, oldest first, without their content.
    #[tool]
    async fn list_archived_items(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<ListArchivedItems>,
    ) -> Result<Json<ItemList>, String> {
        let list = self
            .core
            .list_archived_items(&user, params.shelf_id)
            .await
            .map_err(tool_error)?;
        Ok(Json(ItemList {
            items: list.into_iter().map(ItemSummary::from).collect(),
        }))
    }

    /// Get an item, with all its data (`json_content`). Works on archived items
    /// too.
    #[tool]
    async fn get_item(
        &self,
        user: AuthUser,
        Parameters(params): Parameters<GetItem>,
    ) -> Result<Json<Item>, String> {
        let item = self
            .core
            .get_item(&user, params.shelf_id, params.id)
            .await
            .map_err(tool_error)?;
        Ok(Json(item.into()))
    }

    async fn list(&self, user: &AuthUser, archived: bool) -> Result<Json<ShelfList>, String> {
        let list = self
            .core
            .list_shelves(user, archived)
            .await
            .map_err(tool_error)?;
        Ok(Json(ShelfList {
            shelves: list.into_iter().map(ShelfSummary::from).collect(),
        }))
    }
}

// Implements rmcp's `ServerHandler` trait, i.e. the glue that answers MCP
// requests like "list tools"/"call tool", using the router above. Without this,
// `MyShelf` would be a plain struct that MCP clients can't talk to.
// `name` is how the server introduces itself to AI apps. The version sent with
// it is the one in `Cargo.toml`.
#[tool_handler(name = "MyShelf")]
impl ServerHandler for MyShelf {}
