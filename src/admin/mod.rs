//! Platform administration from the command line (alpha phase): granting
//! platform admins and opening communities. Shell access to the server is
//! the trust boundary: these commands are not reachable from the web.

pub mod community;
pub mod data_controller;
pub mod pause;
pub mod publisher;
pub mod subdomain;

use lettre::Address;
use sqlx::{PgConnection, PgPool};

use crate::domain::ids::UserId;

/// Why an administration command failed.
#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    /// The last platform administrator cannot be removed.
    #[error("cannot revoke the last platform administrator")]
    LastAdmin,
    /// The account does not exist and no name was given to create it.
    #[error("no account for this address: pass --first-name and --last-name to create it")]
    NamesRequired,
    /// The acting user is not a platform administrator.
    #[error("{0} is not a platform administrator")]
    NotPlatformAdmin(String),
    /// A value given on the command line is invalid.
    #[error("{0}")]
    InvalidInput(String),
    /// The database failed.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// What `grant` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantOutcome {
    /// The person is now a platform administrator.
    Granted,
    /// The person already was one: nothing changed.
    AlreadyAdmin,
}

/// What `revoke` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// The person is no longer a platform administrator.
    Revoked,
    /// The person was not one: nothing changed.
    WasNotAdmin,
}

/// A person's name, required to create an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonName {
    /// First name.
    pub first_name: String,
    /// Last name.
    pub last_name: String,
}

/// Finds the account for `email`, creating it with `name` if needed.
pub(crate) async fn find_or_create_user(
    conn: &mut PgConnection,
    email: &Address,
    name: Option<&PersonName>,
) -> Result<UserId, AdminError> {
    let existing = sqlx::query_scalar!(
        r#"select id as "id: UserId" from users where email = $1::text::citext"#,
        email.to_string()
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let name = name.ok_or(AdminError::NamesRequired)?;
    Ok(sqlx::query_scalar!(
        r#"insert into users (email, first_name, last_name) values ($1::text::citext, $2, $3)
           returning id as "id: UserId""#,
        email.to_string(),
        name.first_name.trim(),
        name.last_name.trim()
    )
    .fetch_one(conn)
    .await?)
}

/// Makes `email` a platform administrator, creating the account if needed.
///
/// # Errors
///
/// Returns [`AdminError::NamesRequired`] if the account does not exist and
/// `name` is `None`, or the database error.
pub async fn grant(
    db: &PgPool,
    email: &Address,
    name: Option<&PersonName>,
) -> Result<GrantOutcome, AdminError> {
    let mut tx = db.begin().await?;
    let user = find_or_create_user(&mut tx, email, name).await?;
    let inserted = sqlx::query!(
        "insert into platform_admins (user_id) values ($1) on conflict (user_id) do nothing",
        user as UserId
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(if inserted == 1 {
        GrantOutcome::Granted
    } else {
        GrantOutcome::AlreadyAdmin
    })
}

/// Removes `email` from the platform administrators.
///
/// # Errors
///
/// Returns [`AdminError::LastAdmin`] if this is the last administrator, or
/// the database error.
pub async fn revoke(db: &PgPool, email: &Address) -> Result<RevokeOutcome, AdminError> {
    let mut tx = db.begin().await?;
    // Locking every admin row makes two concurrent revokes count one at a time.
    let admins = sqlx::query_scalar!(
        r#"select u.email::text as "email!" from platform_admins a
           join users u on u.id = a.user_id
           for update of a"#
    )
    .fetch_all(&mut *tx)
    .await?;
    let target = email.to_string().to_lowercase();
    if !admins.iter().any(|admin| admin.to_lowercase() == target) {
        return Ok(RevokeOutcome::WasNotAdmin);
    }
    if admins.len() == 1 {
        return Err(AdminError::LastAdmin);
    }
    sqlx::query!(
        "delete from platform_admins
         where user_id = (select id from users where email = $1::text::citext)",
        email.to_string()
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(RevokeOutcome::Revoked)
}
/// Checks that `email` belongs to a platform administrator, returning their account.
pub(crate) async fn platform_admin(
    conn: &mut PgConnection,
    email: &Address,
) -> Result<UserId, AdminError> {
    sqlx::query_scalar!(
        r#"select u.id as "id: UserId" from users u
           join platform_admins a on a.user_id = u.id
           where u.email = $1::text::citext"#,
        email.to_string()
    )
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AdminError::NotPlatformAdmin(email.to_string()))
}

/// What `erase_account` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErasureOutcome {
    /// The account was erased, with this many memberships (co-members
    /// included).
    Erased {
        /// Memberships retired.
        memberships: u64,
    },
    /// No account uses this address (perhaps already erased).
    NoSuchAccount,
}

/// How many memberships erasing the account of `email` would retire, or
/// `None` without such an account: the preview of `erase_account`.
///
/// # Errors
///
/// Returns the database error.
pub async fn erasure_preview(db: &PgPool, email: &Address) -> Result<Option<i64>, AdminError> {
    Ok(sqlx::query_scalar!(
        r#"select (select count(*) from memberships m
                   where m.status <> 'removed'
                     and (m.user_id = u.id
                          or m.owner_membership_id in (select o.id from memberships o
                                                       where o.user_id = u.id))) as "count!"
           from users u where u.email = $1::text::citext"#,
        email.to_string()
    )
    .fetch_optional(db)
    .await?)
}

/// Erases the account of `email` on a request received by email (0038,
/// `gdpr.md` §8), as the platform admin `acting_admin`.
///
/// # Errors
///
/// Returns [`AdminError::NotPlatformAdmin`] if `acting_admin` is not one,
/// or the database error.
pub async fn erase_account(
    db: &PgPool,
    email: &Address,
    acting_admin: &Address,
) -> Result<ErasureOutcome, AdminError> {
    let mut tx = db.begin().await?;
    let admin = platform_admin(&mut tx, acting_admin).await?;
    let Some(user) = sqlx::query_scalar!(
        r#"select id as "id: UserId" from users where email = $1::text::citext"#,
        email.to_string()
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(ErasureOutcome::NoSuchAccount);
    };
    let memberships =
        crate::gdpr::erase_account(&mut tx, user, crate::gdpr::Erasure::PlatformAdmin(admin))
            .await?;
    tx.commit().await?;
    Ok(ErasureOutcome::Erased { memberships })
}
