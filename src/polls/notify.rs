//! The poll emails, sent by jobs. Email 06 (a poll opened) goes to every
//! owner and active co-member of the households called to vote. Everything
//! is read at send time, and nothing is sent once the poll closed or the
//! recipient left.

use sqlx::{PgConnection, PgPool};

use crate::domain::enums::{MembershipStatus, PollStatus};
use crate::domain::ids::{CommunityId, MembershipId, PollId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{Job, PollEmail, enqueue_job};
use crate::links::Links;
use crate::lots::list::display_name;
use crate::mail::Mailer;
use crate::mail::templates::{PollOpenedMention, poll_opened_email};
use crate::settings::identity::paragraphs;

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("poll email: {error}"))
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
                  s.title, c.name as community_name, c.subdomain,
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
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}#poll", row.subject_id));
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
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("poll email: invalid address".to_owned()))?;
    let message =
        poll_opened_email(to, &row.community_name, &privacy_url, &mention).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
