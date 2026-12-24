// The business logic (specs.md, "Architecture"): what MyShelf does, whoever
// asks: the MCP tools (`mcp_api.rs`) today, a REST API later. It reads and
// writes through `db`, its private module, and knows nothing of HTTP, MCP or
// SQL.
//
// Its API is the methods of `Core`. They take the logged-in user (`AuthUser`)
// and only ever act on that user's data.

use std::fmt;

use uuid::Uuid;

use crate::auth::AuthUser;
use crate::config::DatabaseConfig;

// Private: only the core (this module and its children) can use the database.
mod db;
pub mod items;
pub mod schema;
pub mod shelves;

/// The business logic, with what it needs to run (the database). Cheap to
/// clone: clones share the same connections. Built once at startup and given
/// to every interface (MCP, later REST).
#[derive(Clone)]
pub struct Core {
    db: db::Db,
}

/// Why the core refused or failed a request. Except for `Storage`, the
/// message (`Display`) is meant for the caller: it says what to change.
#[derive(Debug)]
pub enum Error {
    /// The user has no shelf with this id (or someone else does, which they
    /// must not learn).
    ShelfNotFound(Uuid),
    /// The user has no item with this id (or someone else does, which they
    /// must not learn).
    ItemNotFound(Uuid),
    /// The shelf is archived, so it can't be changed.
    ShelfArchived(Uuid),
    /// The item is archived, so it can't be changed.
    ItemArchived(Uuid),
    /// A value sent is not acceptable; says which and why.
    Invalid(String),
    /// The database failed. The cause is for the logs only: it is of no use
    /// to the caller, and may say more than they should know.
    Storage(anyhow::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ShelfNotFound(id) => write!(f, "No shelf with id {id}."),
            Self::ItemNotFound(id) => write!(f, "No item with id {id}."),
            Self::ShelfArchived(id) => write!(
                f,
                "Shelf {id} is archived, so it can't be changed: unarchive it first."
            ),
            Self::ItemArchived(id) => write!(
                f,
                "Item {id} is archived, so it can't be changed: unarchive it first."
            ),
            Self::Invalid(reason) => f.write_str(reason),
            Self::Storage(_) => {
                f.write_str("MyShelf's storage is unavailable right now, try again later.")
            }
        }
    }
}

impl From<db::Error> for Error {
    fn from(error: db::Error) -> Self {
        Self::Storage(error.into())
    }
}

/// How to page through a list: `limit` items per call, starting after
/// `cursor`.
pub struct PageRequest {
    /// Items per call. `None` for the default limit.
    pub limit: Option<u32>,
    /// The `next_cursor` of the previous page. `None` to start at the
    /// beginning of the list.
    pub cursor: Option<Uuid>,
}

/// One page of a list.
pub struct Page<T> {
    /// The items of this page, at most the requested `limit`.
    pub items: Vec<T>,
    /// The cursor to pass as `PageRequest::cursor` to get the next page,
    /// `None` when this is the last page.
    pub next_cursor: Option<Uuid>,
}

impl Core {
    /// Connects to the database, then brings its schema up to date.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached or a migration fails.
    pub async fn connect(config: &DatabaseConfig) -> anyhow::Result<Self> {
        let db = db::Db::connect(config).await?;
        db.migrate().await?;
        Ok(Self { db })
    }

    /// The id of the logged-in user, creating their `MyShelf` account on their
    /// first request.
    ///
    /// # Errors
    /// `Storage` if the database fails.
    pub async fn get_or_create_user(&self, user: &AuthUser) -> Result<Uuid, Error> {
        Ok(self
            .db
            .get_or_create_user(&user.issuer, &user.subject)
            .await?)
    }
}

/// Longest name of a shelf or an item, in characters.
pub(crate) const MAX_NAME_CHARS: usize = 200;

/// The name, without the spaces around it.
pub(crate) fn check_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::Invalid("The name can't be empty.".to_string()));
    }
    check_length("name", name, MAX_NAME_CHARS)?;
    Ok(name)
}

pub(crate) fn check_length(field: &str, value: &str, max_chars: usize) -> Result<(), Error> {
    let chars = value.chars().count();
    if chars > max_chars {
        return Err(Error::Invalid(format!(
            "The {field} is too long: {chars} characters, the maximum is {max_chars}."
        )));
    }
    Ok(())
}

/// How many items a list returns when `limit` is left out.
const DEFAULT_PAGE_LIMIT: u32 = 50;
/// Most items a list can return in one call.
const MAX_PAGE_LIMIT: u32 = 200;

/// The `limit` of a page request: the default when left out.
///
/// # Errors
/// `Invalid` if the limit is 0 or larger than `MAX_PAGE_LIMIT`.
pub(crate) fn check_page_limit(limit: Option<u32>) -> Result<u32, Error> {
    match limit {
        Some(0) => Err(Error::Invalid("The limit must be at least 1.".to_string())),
        Some(limit) if limit > MAX_PAGE_LIMIT => Err(Error::Invalid(format!(
            "The limit is too large: {limit}, the maximum is {MAX_PAGE_LIMIT}."
        ))),
        Some(limit) => Ok(limit),
        None => Ok(DEFAULT_PAGE_LIMIT),
    }
}

/// The page of a list read with one extra row (`limit + 1`): at most `limit`
/// items, and the cursor of the next page when more rows exist. Ids are
/// `uuidv7()`s, so lists order by id (oldest first) and the cursor is the id
/// of the page's last item: the next page continues right after it, even if
/// rows were added or removed in between.
pub(crate) fn page_of<T>(mut rows: Vec<T>, limit: u32, id: impl Fn(&T) -> Uuid) -> Page<T> {
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    // `has_more` means `limit` rows remain, and `limit` is at least 1.
    let next_cursor = has_more.then(|| id(rows.last().expect("limit is at least 1")));
    Page {
        items: rows,
        next_cursor,
    }
}
