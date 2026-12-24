-- The default search order (most recently updated first) reads a shelf's
-- active items in (updated_at, id) order, page after page: this index keeps
-- each page an index scan, with no sort step. The other sort orders sort one
-- shelf's items in memory, which is cheap at this scale, so they get none.
CREATE INDEX items_shelf_updated_idx ON items (shelf_id, updated_at DESC, id DESC)
    WHERE archived_at IS NULL;
