-- Shelves: collections of items sharing the same structure, e.g. "Movies".
--
-- Stored unencrypted for now. Envelope encryption (specs.md, "Encryption")
-- comes next: it will turn the text columns below into encrypted ones.

-- A shelf. Whose it is: see `user_shelves`.
CREATE TABLE shelves (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    title text NOT NULL,
    description text NOT NULL,
    -- The JSON Schema every item of the shelf follows, as JSON text. Not
    -- `jsonb`: it reorders object keys, and the order of an item's properties
    -- matters to whoever reads the schema.
    json_schema text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- Set while the shelf is archived: it is then read-only.
    archived_at timestamptz
);

-- Which user can use which shelf: for now, a shelf has exactly one row here,
-- its owner's (sharing is out of scope). Encryption will add the user's
-- encrypted copy of the shelf's key to it.
--
-- Deleting a user deletes these rows but not the shelves: deleting an
-- account, when it exists, must delete them itself.
CREATE TABLE user_shelves (
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    shelf_id uuid NOT NULL REFERENCES shelves (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- Also the index listing a user's shelves.
    PRIMARY KEY (user_id, shelf_id)
);
