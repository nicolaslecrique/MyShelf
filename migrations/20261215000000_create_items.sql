-- Items: individual records in a shelf, e.g. "Love Actually" in "Movies".
-- Each item follows the JSON Schema of its shelf.
--
-- Stored unencrypted for now, like shelves (see the shelves migration).
-- Whose an item is: through its shelf, see `user_shelves`. Every query reaches
-- an item through its shelf's row there, never through the item alone.

CREATE TABLE items (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    -- The shelf the item belongs to. Deleting a shelf deletes its items.
    shelf_id uuid NOT NULL REFERENCES shelves (id) ON DELETE CASCADE,
    name text NOT NULL,
    -- The item's data, following the shelf's JSON Schema, as JSON text. Not
    -- `jsonb`: it reorders object keys, and the order of an item's properties
    -- matters to whoever reads the content.
    json_content text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- Set while the item is archived: it is then read-only, and out of search
    -- results.
    archived_at timestamptz
);

-- The index listing a shelf's items, oldest first (search, archived list).
CREATE INDEX items_shelf_id_idx ON items (shelf_id, id);
