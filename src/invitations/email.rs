//! Email 01, sent by the `email.invitation` job. The invitation token is
//! created here, at send time, so it never sits in clear in the job queue;
//! sending a new one (the reminder) revokes the previous one.

use sqlx::PgPool;

use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::domain::tantiemes::TantiemesTotal;
use crate::jobs::JobError;
use crate::jobs::job::InvitationEmail;
use crate::links::Links;
use crate::lots::weight::current_lots_of;
use crate::mail::Mailer;
use crate::mail::templates::{Invitation, invitation_email};
use crate::security::token::SecretToken;

/// Path of the invitation pages, followed by the token.
pub const INVITATION_PATH: &str = "/invitation/";

/// How long an invitation link works.
pub(crate) const INVITATION_LIFETIME_DAYS: i32 = 14;

/// A new invitation link for `membership`, valid 14 days; the previous
/// unused ones are revoked. Only the token's hash is stored.
///
/// # Errors
///
/// Returns the database error, or one if no random token can be drawn.
pub(crate) async fn new_invitation_token(
    db: &PgPool,
    community: CommunityId,
    membership: MembershipId,
    user: UserId,
) -> Result<SecretToken, Box<dyn std::error::Error + Send + Sync>> {
    let token = SecretToken::generate()?;
    let token_hash = token.hash();
    let mut tx = db.begin().await?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'invitation' and membership_id = $1
           and used_at is null and revoked_at is null",
        membership as MembershipId
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, expires_at)
         values ($1, 'invitation', $2, $3, $4, now() + make_interval(days => $5))",
        token_hash.as_bytes(),
        user as UserId,
        community as CommunityId,
        membership as MembershipId,
        INVITATION_LIFETIME_DAYS
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(token)
}

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("invitation email: {error}"))
}

/// Runs the `email.invitation` job. Nothing is sent if the owner is no
/// longer `invited` (they answered meanwhile) or owns no lot any more.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer
/// fails; a permanent one if the community has no data controller.
pub async fn send_invitation<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: InvitationEmail,
) -> Result<(), JobError> {
    let owner = sqlx::query!(
        r#"select u.id as "user_id: UserId", u.email::text as "email?", u.first_name, u.last_name,
                  m.status as "status: MembershipStatus",
                  c.name as community_name, c.subdomain, c.data_controller_name
           from memberships m
           join users u on u.id = m.user_id
           join communities c on c.id = m.community_id
           where m.id = $1 and m.community_id = $2"#,
        job.membership_id as MembershipId,
        job.community_id as CommunityId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("invitation email: no such membership".to_owned()))?;
    let (Some(email), Some(first_name), Some(last_name)) =
        (owner.email, owner.first_name, owner.last_name)
    else {
        tracing::info!("invitation not sent: anonymized account");
        return Ok(());
    };
    if owner.status != MembershipStatus::Invited {
        tracing::info!("invitation not sent: the owner already answered");
        return Ok(());
    }
    let data_controller = owner
        .data_controller_name
        .ok_or_else(|| JobError::Permanent("invitation email: no data controller".to_owned()))?;

    let lots = current_lots_of(db, job.membership_id)
        .await
        .map_err(retryable)?;
    if lots.is_empty() {
        tracing::info!("invitation not sent: the owner has no lot any more");
        return Ok(());
    }
    let tantiemes = TantiemesTotal::sum(lots.iter().map(|lot| lot.tantiemes))
        .map_err(|error| JobError::Permanent(format!("invitation email: {error}")))?;
    let numbers: Vec<String> = lots.into_iter().map(|lot| lot.number).collect();

    let token = new_invitation_token(db, job.community_id, job.membership_id, owner.user_id)
        .await
        .map_err(retryable)?;

    let subdomain = Subdomain::from_host_label(&owner.subdomain).map_err(retryable)?;
    let join_url = links.community_url(&subdomain, &format!("{INVITATION_PATH}{}", token.expose()));
    let decline_url = format!("{join_url}/decline");
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let invitation = Invitation {
        first_name: &first_name,
        last_name: &last_name,
        data_controller: &data_controller,
        tantiemes: tantiemes.get(),
        lots: &numbers,
        join_url: &join_url,
        decline_url: &decline_url,
        reminder: job.reminder,
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("invitation email: invalid address".to_owned()))?;
    let message = invitation_email(to, &owner.community_name, &privacy_url, &invitation)
        .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
