//! Email 01, sent by the `email.invitation` job. The invitation token is
//! created here, at send time, so it never sits in clear in the job queue;
//! sending a new one (the reminder) revokes the previous one.

use sqlx::PgPool;

use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, MembershipId};
use crate::domain::subdomain::Subdomain;
use crate::domain::tantiemes::{Tantiemes, TantiemesTotal};
use crate::jobs::JobError;
use crate::jobs::job::InvitationEmail;
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::{Invitation, invitation_email};
use crate::security::token::SecretToken;

/// Path of the invitation pages, followed by the token.
pub const INVITATION_PATH: &str = "/invitation/";

/// How long an invitation link works.
pub(crate) const INVITATION_LIFETIME_DAYS: i32 = 14;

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
        r#"select u.id as user_id, u.email::text as "email?", u.first_name, u.last_name,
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

    let lots = sqlx::query!(
        r#"select l.number, lt.amount as "amount: Tantiemes"
           from lot_ownerships o
           join lots l on l.id = o.lot_id
           join lot_tantiemes lt on lt.lot_id = l.id
           join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
           where o.owner_membership_id = $1 and o.valid_during @> now()
           order by substring(l.number from '^[0-9]+')::bigint nulls last, l.number"#,
        job.membership_id as MembershipId
    )
    .fetch_all(db)
    .await
    .map_err(retryable)?;
    if lots.is_empty() {
        tracing::info!("invitation not sent: the owner has no lot any more");
        return Ok(());
    }
    let tantiemes = TantiemesTotal::sum(lots.iter().map(|lot| lot.amount))
        .map_err(|error| JobError::Permanent(format!("invitation email: {error}")))?;
    let numbers: Vec<String> = lots.into_iter().map(|lot| lot.number).collect();

    let token = SecretToken::generate().map_err(retryable)?;
    let token_hash = token.hash();
    let mut tx = db.begin().await.map_err(retryable)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'invitation' and membership_id = $1
           and used_at is null and revoked_at is null",
        job.membership_id as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    sqlx::query!(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, expires_at)
         values ($1, 'invitation', $2, $3, $4, now() + make_interval(days => $5))",
        token_hash.as_bytes(),
        owner.user_id,
        job.community_id as CommunityId,
        job.membership_id as MembershipId,
        INVITATION_LIFETIME_DAYS
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    tx.commit().await.map_err(retryable)?;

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
