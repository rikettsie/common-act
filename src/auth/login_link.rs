//! Login links: created and emailed by the `email.login_link` job, at send
//! time, so the token in clear never sits in the job queue.

use sqlx::PgPool;

use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::LoginLinkEmail;
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::login_link_email;
use crate::security::token::SecretToken;

/// Path of the login confirmation page, followed by the token.
pub const LOGIN_LINK_PATH: &str = "/connexion/lien/";

fn internal(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("login link: {error}"))
}

/// Runs the `email.login_link` job: revokes the person's unused login links
/// in this community, creates a new one valid 15 minutes, and emails it.
///
/// Nothing is sent if the person is no longer an active member: the job
/// then succeeds without effect.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_login_link<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: LoginLinkEmail,
) -> Result<(), JobError> {
    let recipient = sqlx::query!(
        r#"select u.email::text as "email!", c.name, c.subdomain
           from users u
           join memberships m on m.user_id = u.id and m.status = 'active'
           join communities c on c.id = m.community_id
           where u.id = $1 and c.id = $2 and u.email is not null"#,
        job.user_id as _,
        job.community_id as _
    )
    .fetch_optional(db)
    .await
    .map_err(internal)?;
    let Some(recipient) = recipient else {
        tracing::info!("login link not sent: no active membership");
        return Ok(());
    };

    let token = SecretToken::generate().map_err(internal)?;
    let token_hash = token.hash();
    let mut tx = db.begin().await.map_err(internal)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'login' and user_id = $1 and community_id = $2
           and used_at is null and revoked_at is null",
        job.user_id as _,
        job.community_id as _
    )
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    sqlx::query!(
        "insert into tokens (token_hash, purpose, user_id, community_id, expires_at)
         values ($1, 'login', $2, $3, now() + interval '15 minutes')",
        token_hash.as_bytes(),
        job.user_id as _,
        job.community_id as _
    )
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    let subdomain = Subdomain::from_host_label(&recipient.subdomain).map_err(internal)?;
    let login_url =
        links.community_url(&subdomain, &format!("{LOGIN_LINK_PATH}{}", token.expose()));
    let privacy_url = links.community_url(&subdomain, "/donnees-personnelles");
    let to = recipient
        .email
        .parse()
        .map_err(|_| JobError::Permanent("login link: invalid stored address".to_owned()))?;
    let email =
        login_link_email(to, &recipient.name, &login_url, &privacy_url).map_err(internal)?;
    mailer.send(&email).await?;
    Ok(())
}
