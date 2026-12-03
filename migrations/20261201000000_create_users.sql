-- Users, and the accounts at identity providers they log in with.
--
-- Ids are `uuidv7()` (PostgreSQL 18+): time-ordered, so new rows are appended
-- to the primary key index instead of being scattered across it.

-- Keeps `updated_at` current on every UPDATE, so no query can forget it.
CREATE FUNCTION set_updated_at() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at = now();
    RETURN NEW;
END;
$$;

-- A MyShelf account. All of a user's data will reference it.
CREATE TABLE users (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TRIGGER users_set_updated_at
BEFORE UPDATE ON users
FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- An account at an identity provider, linked to the user it logs in as. A user
-- can have several, e.g. after moving to another provider.
CREATE TABLE user_identities (
    id uuid PRIMARY KEY DEFAULT uuidv7(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- The provider's issuer URL, exactly as in its tokens' `iss` claim.
    issuer text NOT NULL,
    -- The account's id at that provider: the tokens' `sub` claim.
    subject text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    -- Prevents duplicate links for the same external account. OpenID Connect
    -- identifies an account by this pair: a `sub` is unique only within its
    -- issuer.
    CONSTRAINT uq_issuer_subject UNIQUE (issuer, subject)
);

-- A user's identities: for the foreign key (deleting a user) and lookups by user.
CREATE INDEX user_identities_user_id_idx ON user_identities (user_id);
