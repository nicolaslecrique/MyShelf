// Users, and the identity provider accounts they log in with.

use uuid::Uuid;

use super::{Db, Tx};

impl Db {
    /// The id of the user who logs in with the account `subject` at the
    /// identity provider `issuer`, creating the user on their first visit.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn get_or_create_user(
        &self,
        issuer: &str,
        subject: &str,
    ) -> Result<Uuid, sqlx::Error> {
        // Usually the user exists: a read only, no transaction.
        if let Some(user_id) = self.find_user(issuer, subject).await? {
            return Ok(user_id);
        }
        self.create_user(issuer, subject).await
    }

    /// The id of the user linked to the identity, if there is one.
    async fn find_user(&self, issuer: &str, subject: &str) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar!(
            "SELECT user_id FROM user_identities WHERE issuer = $1 AND subject = $2",
            issuer,
            subject,
        )
        .fetch_optional(&self.pool)
        .await
    }

    /// Creates a user and links the identity to it, in one transaction, and
    /// returns the id of the user linked to the identity.
    async fn create_user(&self, issuer: &str, subject: &str) -> Result<Uuid, sqlx::Error> {
        // Several requests of a new user can get here at once:
        // the unique (issuer, subject) constraint lets only one link its user.
        // The others wait for it to commit, then `DO UPDATE` (a no-op, where
        // `DO NOTHING` would return no row) gives them its user's id.
        let mut tx = self.pool.begin().await?;
        let new_user_id = sqlx::query_scalar!("INSERT INTO users DEFAULT VALUES RETURNING id")
            .fetch_one(&mut *tx)
            .await?;
        let user_id = sqlx::query_scalar!(
            "INSERT INTO user_identities (user_id, issuer, subject) VALUES ($1, $2, $3)
             ON CONFLICT (issuer, subject) DO UPDATE SET subject = EXCLUDED.subject
             RETURNING user_id",
            new_user_id,
            issuer,
            subject,
        )
        .fetch_one(&mut *tx)
        .await?;
        // If another request linked the identity first, dropping `tx` without
        // committing rolls back the user created here, which nothing uses.
        if user_id == new_user_id {
            tx.commit().await?;
        }
        Ok(user_id)
    }
}

impl Tx {
    /// Makes the other transactions that call this for the same user wait
    /// until this one ends. Taken first by every change to a user's shelves,
    /// so that their checks (e.g. "no other shelf has this title") still hold
    /// when the change is saved.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn lock_user(&mut self, user_id: Uuid) -> Result<(), sqlx::Error> {
        // `NO KEY UPDATE`: the weakest row lock that excludes itself. It still
        // lets other transactions insert rows referencing the user.
        sqlx::query_scalar!(
            "SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE",
            user_id
        )
        .fetch_one(&mut *self.tx)
        .await?;
        Ok(())
    }
}
