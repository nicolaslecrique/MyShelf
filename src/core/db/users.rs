// Users, and the identity provider accounts they log in with.

use uuid::Uuid;

use super::{Db, Error};

impl Db {
    /// The id of the user who logs in with the account `subject` at the
    /// identity provider `issuer`, creating the user on their first visit.
    ///
    /// # Errors
    /// Returns an error if the database can't be reached.
    pub async fn get_or_create_user(&self, issuer: &str, subject: &str) -> Result<Uuid, Error> {
        // Usually the user exists: a read only, no transaction.
        if let Some(user_id) = self.find_user(issuer, subject).await? {
            return Ok(user_id);
        }
        self.create_user(issuer, subject).await
    }

    /// The id of the user linked to the identity, if there is one.
    async fn find_user(&self, issuer: &str, subject: &str) -> Result<Option<Uuid>, Error> {
        sqlx::query_scalar!(
            "SELECT user_id FROM user_identities WHERE issuer = $1 AND subject = $2",
            issuer,
            subject,
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::from)
    }

    /// Creates a user and links the identity to it, in one transaction, and
    /// returns the id of the user linked to the identity.
    async fn create_user(&self, issuer: &str, subject: &str) -> Result<Uuid, Error> {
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
