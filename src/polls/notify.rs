//! The poll emails, sent by jobs. Email 06 (a poll opened) goes to every
//! owner and active co-member of the households called to vote. Everything
//! is read at send time, and nothing is sent once the poll closed or the
//! recipient left.

use sqlx::{PgConnection, PgPool};

use crate::domain::enums::{MembershipStatus, PollStatus};
use crate::domain::ids::{CommunityId, MembershipId, PollId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{Job, PollEmail, enqueue_job};
use crate::links::Links;
use crate::lots::list::display_name;
use crate::mail::Mailer;
use crate::mail::templates::{PollOpenedMention, poll_opened_email};
use crate::polls::email_vote::VOTE_LINK_PATH;
use crate::security::token::SecretToken;
use crate::settings::identity::paragraphs;

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("poll email: {error}"))
}

/// A new personal vote link for the recipient of `job`, valid until the
/// poll's deadline; the one sent before, if still valid, stops working
/// (at most one valid link per person and poll).
async fn vote_link(db: &PgPool, job: &PollEmail, user: UserId) -> Result<SecretToken, JobError> {
    let token = SecretToken::generate().map_err(retryable)?;
    let token_hash = token.hash();
    let mut tx = db.begin().await.map_err(retryable)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'vote' and poll_id = $1 and membership_id = $2
           and used_at is null and revoked_at is null",
        job.poll_id as PollId,
        job.recipient as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    sqlx::query!(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, poll_id,
                             expires_at)
         select $1, 'vote', $2, $3, $4, p.id, p.deadline from polls p where p.id = $5",
        token_hash.as_bytes(),
        user as UserId,
        job.community_id as CommunityId,
        job.recipient as MembershipId,
        job.poll_id as PollId
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    tx.commit().await.map_err(retryable)?;
    Ok(token)
}

/// Queues email 06 for every owner and active co-member of the households
/// called to vote on `poll`.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn tell_electors(
    conn: &mut PgConnection,
    community: CommunityId,
    poll: PollId,
) -> Result<(), sqlx::Error> {
    let recipients = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from poll_electors e
           join memberships m on m.id = e.owner_membership_id
                              or (m.owner_membership_id = e.owner_membership_id
                                  and m.role = 'co_member')
           where e.poll_id = $1 and m.status = 'active'"#,
        poll as PollId
    )
    .fetch_all(&mut *conn)
    .await?;
    for recipient in recipients {
        let job = Job::PollOpenedEmail(PollEmail {
            community_id: community,
            poll_id: poll,
            recipient,
        });
        let dedup = format!("poll_opened:{poll}:{recipient}");
        enqueue_job(&mut *conn, &job, Some(&dedup)).await?;
    }
    Ok(())
}

/// Runs the `email.poll_opened` job (email 06), unless the poll closed or
/// the recipient left meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_poll_opened<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as recipient_first_name,
                  rm.status as "recipient_status: MembershipStatus",
                  p.status as "poll_status: PollStatus", p.deadline > now() as "before_deadline!",
                  p.question, p.is_anonymous, p.subject_id,
                  to_char((p.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  s.title, c.name as community_name, c.subdomain, rm.user_id as "user_id: UserId",
                  e.weight as "weight?",
                  partner.first_name as "partner_first?", partner.last_name as "partner_last?"
           from polls p
           join subjects s on s.id = p.subject_id
           join communities c on c.id = p.community_id
           join memberships rm on rm.id = $3 and rm.community_id = p.community_id
           join users r on r.id = rm.user_id
           left join poll_electors e
                  on e.poll_id = p.id
                 and e.owner_membership_id = coalesce(rm.owner_membership_id, rm.id)
           -- The other active member of the household, who shares the vote.
           left join lateral (
               select pu.first_name, pu.last_name
               from memberships pm join users pu on pu.id = pm.user_id
               where pm.status = 'active' and pm.id <> rm.id
                 and (pm.id = coalesce(rm.owner_membership_id, rm.id)
                      or pm.owner_membership_id = coalesce(rm.owner_membership_id, rm.id))
               limit 1
           ) partner on true
           where p.id = $1 and p.community_id = $2"#,
        job.poll_id as PollId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("poll email: no such poll or recipient".to_owned()))?;
    let (Some(email), Some(first_name), Some(weight)) =
        (row.email, row.recipient_first_name, row.weight)
    else {
        tracing::info!("poll email not sent: recipient not called to vote");
        return Ok(());
    };
    if row.recipient_status != MembershipStatus::Active
        || row.poll_status != PollStatus::Open
        || !row.before_deadline
    {
        tracing::info!("poll email not sent: recipient left or poll closed");
        return Ok(());
    }
    let token = vote_link(db, &job, row.user_id).await?;
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}#poll", row.subject_id));
    let vote_url = links.community_url(&subdomain, &format!("{VOTE_LINK_PATH}{}", token.expose()));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let proposal = paragraphs(&row.question);
    let shared_with = match (row.partner_first.as_deref(), row.partner_last.as_deref()) {
        (None, None) => None,
        (first, last) => Some(display_name(first, last)),
    };
    let mention = PollOpenedMention {
        recipient_first_name: &first_name,
        title: &row.title,
        proposal: &proposal,
        last_day: &row.last_day,
        weight: i64::from(weight),
        shared_with: shared_with.as_deref(),
        anonymous: row.is_anonymous,
        url: &url,
        vote_url: &vote_url,
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("poll email: invalid address".to_owned()))?;
    let message =
        poll_opened_email(to, &row.community_name, &privacy_url, &mention).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
