//! Email 02, sent by the `email.co_member_invitation` job, with a link
//! created at send time (no reminder: the owner typed the address).

use sqlx::PgPool;

use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::invitations::email::{INVITATION_PATH, new_invitation_token};
use crate::jobs::JobError;
use crate::jobs::job::CoMemberInvitationEmail;
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::{CoMemberInvitation, co_member_invitation_email};

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("co-member invitation email: {error}"))
}

/// Runs the `email.co_member_invitation` job. Nothing is sent if the
/// co-member is no longer `invited` (answered, or cancelled by the owner).
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_co_member_invitation<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: CoMemberInvitationEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select invitee.id as "user_id: UserId", invitee.email::text as "email?",
                  m.status as "status: MembershipStatus",
                  owner.first_name as owner_first_name, owner.last_name as owner_last_name,
                  c.name as community_name, c.subdomain
           from memberships m
           join users invitee on invitee.id = m.user_id
           join memberships om on om.id = m.owner_membership_id
           join users owner on owner.id = om.user_id
           join communities c on c.id = m.community_id
           where m.id = $1 and m.community_id = $2 and m.owner_membership_id = $3"#,
        job.membership_id as MembershipId,
        job.community_id as CommunityId,
        job.owner_membership_id as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("co-member invitation: no such membership".to_owned()))?;
    let (Some(email), Some(owner_first_name), Some(owner_last_name)) =
        (row.email, row.owner_first_name, row.owner_last_name)
    else {
        tracing::info!("co-member invitation not sent: anonymized account");
        return Ok(());
    };
    if row.status != MembershipStatus::Invited {
        tracing::info!("co-member invitation not sent: no longer invited");
        return Ok(());
    }

    let token = new_invitation_token(db, job.community_id, job.membership_id, row.user_id)
        .await
        .map_err(retryable)?;
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let accept_url =
        links.community_url(&subdomain, &format!("{INVITATION_PATH}{}", token.expose()));
    let decline_url = format!("{accept_url}/decline");
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let invitation = CoMemberInvitation {
        owner_first_name: &owner_first_name,
        owner_last_name: &owner_last_name,
        accept_url: &accept_url,
        decline_url: &decline_url,
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("co-member invitation: invalid address".to_owned()))?;
    let message = co_member_invitation_email(to, &row.community_name, &privacy_url, &invitation)
        .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
