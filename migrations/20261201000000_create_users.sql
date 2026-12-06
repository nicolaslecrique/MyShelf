-- Users, and the accounts at identity providers they log in with.
--
-- Ids are `uuidv7()` (PostgreSQL 18+): time-ordered, so new rows are appended
-- to the primary key index instead of being scattered across it.

-- A MyShelf account. All of a user's data will reference it. No `updated_at`
-- yet: nothing in a user can change.
CREATE TABLE users (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    created_at timestamptz NOT NULL DEFAULT now()
);

-- An account at an identity provider, linked to the user it logs in as. A user
-- can have several, e.g. after moving to another provider.
CREATE TABLE user_identities (
    -- The provider's issuer URL, exactly as in its tokens' `iss` claim.
    issuer text NOT NULL,
    -- The account's id at that provider: the tokens' `sub` claim.
    subject text NOT NULL,
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- OpenID Connect identifies an account by this pair: a `sub` is unique
    -- only within its issuer. Also prevents duplicate links for an account.
    PRIMARY KEY (issuer, subject)
);

-- No index on `user_id`: deleting a user (the cascade) scans this table, which
-- is fine for a rare event on a small table. Add one if that becomes slow.
