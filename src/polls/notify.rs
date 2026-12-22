//! The poll emails, sent by jobs. Email 06 (a poll opened) goes to every
//! owner and active co-member of the households called to vote. Everything
//! is read at send time, and nothing is sent once the poll closed or the
//! recipient left.

use sqlx::{PgConnection, PgPool};

use crate::domain::enums::{CsMotionStatus, MembershipStatus, PollOutcome, PollStatus};
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{Job, PollEmail, enqueue_job};
use crate::links::Links;
use crate::lots::list::display_name;
use crate::mail::Mailer;
use crate::mail::templates::{
    PollClosedMention, PollOpenedMention, PollReminderMention, poll_closed_email,
    poll_opened_email, poll_reminder_email,
};
use crate::polls::close::outcome_label;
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

/// What a poll email needs, read at send time.
struct Context {
    email: String,
    first_name: String,
    user: UserId,
    weight: i64,
    title: String,
    proposal: Vec<String>,
    last_day: String,
    anonymous: bool,
    shared_with: Option<String>,
    community_name: String,
    subdomain: String,
    subject: SubjectId,
    household_voted: bool,
    voters: i64,
    electors: i64,
    voters_weight: i64,
    electors_weight: i64,
}

/// The context of `job`; `None` when nothing should be sent: the recipient
/// left or is not called to vote, or the poll is over.
async fn context(db: &PgPool, job: &PollEmail) -> Result<Option<Context>, JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as recipient_first_name,
                  rm.status as "recipient_status: MembershipStatus",
                  p.status as "poll_status: PollStatus", p.deadline > now() as "before_deadline!",
                  p.question, p.is_anonymous, p.subject_id as "subject: SubjectId",
                  to_char((p.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  s.title, c.name as community_name, c.subdomain, rm.user_id as "user_id: UserId",
                  e.weight as "weight?",
                  exists (select 1 from poll_votes v
                          where v.poll_id = p.id
                            and v.owner_membership_id = e.owner_membership_id) as "household_voted!",
                  (select count(*) from poll_votes v where v.poll_id = p.id) as "voters!",
                  (select count(*) from poll_electors a where a.poll_id = p.id) as "electors!",
                  (select coalesce(sum(a.weight), 0) from poll_votes v
                   join poll_electors a on a.poll_id = v.poll_id
                                       and a.owner_membership_id = v.owner_membership_id
                   where v.poll_id = p.id)::bigint as "voters_weight!",
                  (select coalesce(sum(a.weight), 0) from poll_electors a
                   where a.poll_id = p.id)::bigint as "electors_weight!",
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
        return Ok(None);
    };
    if row.recipient_status != MembershipStatus::Active
        || row.poll_status != PollStatus::Open
        || !row.before_deadline
    {
        tracing::info!("poll email not sent: recipient left or poll closed");
        return Ok(None);
    }
    let shared_with = match (row.partner_first.as_deref(), row.partner_last.as_deref()) {
        (None, None) => None,
        (first, last) => Some(display_name(first, last)),
    };
    Ok(Some(Context {
        email,
        first_name,
        user: row.user_id,
        weight: i64::from(weight),
        title: row.title,
        proposal: paragraphs(&row.question),
        last_day: row.last_day,
        anonymous: row.is_anonymous,
        shared_with,
        community_name: row.community_name,
        subdomain: row.subdomain,
        subject: row.subject,
        household_voted: row.household_voted,
        voters: row.voters,
        electors: row.electors,
        voters_weight: row.voters_weight,
        electors_weight: row.electors_weight,
    }))
}

/// The addresses an email of `context` links to: the subject, a new
/// personal vote link, and the privacy notice.
struct Addresses {
    subject: String,
    vote: String,
    privacy: String,
}

async fn addresses(
    db: &PgPool,
    links: &Links,
    job: &PollEmail,
    context: &Context,
) -> Result<Addresses, JobError> {
    let token = vote_link(db, job, context.user).await?;
    let subdomain = Subdomain::from_host_label(&context.subdomain).map_err(retryable)?;
    Ok(Addresses {
        subject: links.community_url(&subdomain, &format!("/subjects/{}#poll", context.subject)),
        vote: links.community_url(&subdomain, &format!("{VOTE_LINK_PATH}{}", token.expose())),
        privacy: links.community_url(&subdomain, "/privacy"),
    })
}

fn recipient(context: &Context) -> Result<lettre::message::Mailbox, JobError> {
    context
        .email
        .parse()
        .map_err(|_| JobError::Permanent("poll email: invalid address".to_owned()))
}

/// Runs the `email.poll_opened` job (email 06), unless the poll closed or
/// the recipient left meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_poll_opened<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let Some(context) = context(db, &job).await? else {
        return Ok(());
    };
    let to = addresses(db, links, &job, &context).await?;
    let mention = PollOpenedMention {
        recipient_first_name: &context.first_name,
        title: &context.title,
        proposal: &context.proposal,
        last_day: &context.last_day,
        weight: context.weight,
        shared_with: context.shared_with.as_deref(),
        anonymous: context.anonymous,
        url: &to.subject,
        vote_url: &to.vote,
    };
    let message = poll_opened_email(
        recipient(&context)?,
        &context.community_name,
        &to.privacy,
        &mention,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.poll_reminder` job (email 07), unless the household
/// voted, the poll closed or the recipient left meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_poll_reminder<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let Some(context) = context(db, &job).await? else {
        return Ok(());
    };
    if context.household_voted {
        tracing::info!("poll reminder not sent: the household voted");
        return Ok(());
    }
    let to = addresses(db, links, &job, &context).await?;
    let mention = PollReminderMention {
        recipient_first_name: &context.first_name,
        title: &context.title,
        proposal: &context.proposal,
        last_day: &context.last_day,
        voters: context.voters,
        electors: context.electors,
        turnout_percent: percent(context.voters_weight, context.electors_weight),
        url: &to.subject,
        vote_url: &to.vote,
    };
    let message = poll_reminder_email(
        recipient(&context)?,
        &context.community_name,
        &to.privacy,
        &mention,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.poll_closed` job (email 08) for one CS member, unless
/// they left or the motion was settled meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_poll_closed<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as "first_name?",
                  rm.status as "recipient_status: MembershipStatus",
                  s.id as "subject: SubjectId", s.title, c.name as community_name, c.subdomain,
                  p.outcome as "outcome: PollOutcome", p.yes_weight, p.no_weight,
                  p.abstain_weight, p.total_weight, p.households_voted, p.households_total,
                  m.status as "motion_status: CsMotionStatus", m.cs_size, m.majority_required,
                  to_char((m.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!"
           from polls p
           join subjects s on s.id = p.subject_id
           join communities c on c.id = p.community_id
           join cs_motions m on m.poll_id = p.id and m.kind = 'poll_certification'
           join memberships rm on rm.id = $3 and rm.community_id = p.community_id
           join users r on r.id = rm.user_id
           where p.id = $1 and p.community_id = $2
           order by m.created_at desc
           limit 1"#,
        job.poll_id as PollId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("poll closed email: no such poll or motion".to_owned()))?;
    let (
        Some(email),
        Some(first_name),
        Some(outcome),
        Some(yes),
        Some(no),
        Some(abstain),
        Some(total),
        Some(voters),
        Some(electors),
    ) = (
        row.email,
        row.first_name,
        row.outcome,
        row.yes_weight,
        row.no_weight,
        row.abstain_weight,
        row.total_weight,
        row.households_voted,
        row.households_total,
    )
    else {
        return Err(JobError::Permanent(
            "poll closed email: results or recipient missing".to_owned(),
        ));
    };
    if row.recipient_status != MembershipStatus::Active
        || row.motion_status != CsMotionStatus::Pending
    {
        tracing::info!("poll closed email not sent: recipient left or motion settled");
        return Ok(());
    }
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}#poll", row.subject));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = PollClosedMention {
        recipient_first_name: &first_name,
        title: &row.title,
        yes,
        no,
        abstain,
        outcome: outcome_label(outcome),
        voters: i64::from(voters),
        electors: i64::from(electors),
        turnout_percent: percent(yes.saturating_add(no).saturating_add(abstain), total),
        cs_majority: i64::from(row.majority_required),
        cs_size: i64::from(row.cs_size),
        last_day: &row.last_day,
        url: &url,
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("poll closed email: invalid address".to_owned()))?;
    let message =
        poll_closed_email(to, &row.community_name, &privacy_url, &mention).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// `part` as a whole percentage of `whole`, rounded down; 0 for an empty whole.
pub(crate) fn percent(part: i64, whole: i64) -> i64 {
    part.saturating_mul(100).checked_div(whole).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turnout_rounds_down_and_survives_an_empty_poll() {
        assert_eq!(percent(200, 500), 40);
        assert_eq!(percent(1, 3), 33);
        assert_eq!(percent(0, 0), 0);
    }
}
