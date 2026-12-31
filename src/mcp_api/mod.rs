// The MyShelf MCP server: the type that holds our tools and combines their
// routers into one.
//
// Tools only translate between MCP and the core (`core/`, the business
// logic): they take the parameters the AI sends, call the core, and turn its
// answer into what the AI reads. Their parameter and result types are declared
// in the submodules, not in the core, because their doc comments are written
// for the AI: rmcp sends them as descriptions in the tools' JSON Schemas.
//
// Each submodule (`shelf.rs`, `item.rs`) has its own `#[tool_router]` impl
// block, which generates a router function (`Self::shelf_router()`,
// `Self::item_router()`). Here we merge them into one router for the
// `ServerHandler`.

mod item;
mod shelf;
mod utils;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::{ServerHandler, tool, tool_handler, tool_router};

use crate::auth::AuthUser;
use crate::core::Core;

use utils::tool_error;

// `#[derive(Clone)]` auto-generates a `.clone()` method. The MCP service creates a
// fresh server handler per request (see the closure in `mcp_service`, `lib.rs`), and the macros
// require the type to be cloneable.
#[derive(Clone)]
// This is the type that *is* our MCP server; its `#[tool]` methods become MCP tools.
pub struct MyShelf {
    core: Core,
}

impl MyShelf {
    pub fn new(core: Core) -> Self {
        Self { core }
    }

    /// Every tool, merged into one router for `ServerHandler`.
    fn all_tools() -> ToolRouter<Self> {
        let mut router = Self::shelf_router();
        router.merge(Self::item_router());
        router.merge(Self::misc_router());
        router
    }
}

// `hello_me` is the one tool that belongs to no resource: it lives here, in its
// own router, merged with the others in `all_tools`.
#[tool_router(router = misc_router, vis = "pub(crate)")]
#[allow(clippy::needless_pass_by_value)]
impl MyShelf {
    /// Greet the logged-in user, confirming `MyShelf` knows who they are.
    #[tool]
    async fn hello_me(&self, user: AuthUser) -> Result<String, String> {
        // The first call of a new user creates their MyShelf account.
        let user_id = self
            .core
            .get_or_create_user(&user)
            .await
            .map_err(tool_error)?;
        Ok(format!(
            "Hello, {}! You are logged in to MyShelf as user {user_id} (identity provider: {}).",
            user.subject, user.issuer
        ))
    }
}

// Implements rmcp's `ServerHandler` trait, i.e. the glue that answers MCP
// requests like "list tools"/"call tool", using the merged router. Without this,
// `MyShelf` would be a plain struct that MCP clients can't talk to.
// `name` is how the server introduces itself to AI apps. The version sent with
// it is the one in `Cargo.toml`.
#[tool_handler(name = "MyShelf", router = Self::all_tools())]
impl ServerHandler for MyShelf {}
