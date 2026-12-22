//! The emails around a closed poll's certification (0030): the reminder to
//! undecided CS members (email 09), then the certified result (email 10) or
//! the refusal (email 11) to every member. None carries a voter's or a CS
//! member's name.

use sqlx::PgPool;

use crate::domain::enums::{CsMotionStatus, MembershipStatus, PollOutcome};
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::PollEmail;
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::{
    CertificationReminderMention, FrozenResults, PollCertifiedMention, PollNotCertifiedMention,
    certification_reminder_email, poll_certified_email, poll_not_certified_email,
};
use crate::polls::close::outcome_label;
use crate::polls::notify::percent;
use crate::settings::identity::paragraphs;

/// What these emails need, read at send time.
struct Context {
    email: String,
    first_name: String,
    active: bool,
    title: String,
    question: String,
    community_name: String,
    subject_url: String,
    register_url: String,
    privacy_url: String,
    outcome: PollOutcome,
    results: FrozenResults,
}

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("certification email: {error}"))
}

fn permanent(reason: &str) -> JobError {
    JobError::Permanent(format!("certification email: {reason}"))
}

async fn context(db: &PgPool, links: &Links, job: &PollEmail) -> Result<Context, JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as "first_name?",
                  rm.status as "recipient_status: MembershipStatus",
                  s.id as "subject: SubjectId", s.title, p.question,
                  c.name as community_name, c.subdomain,
                  p.outcome as "outcome: PollOutcome", p.yes_weight, p.no_weight,
                  p.abstain_weight, p.total_weight, p.households_voted, p.households_total
           from polls p
           join subjects s on s.id = p.subject_id
           join communities c on c.id = p.community_id
           join memberships rm on rm.id = $3 and rm.community_id = p.community_id
           join users r on r.id = rm.user_id
           where p.id = $1 and p.community_id = $2"#,
        job.poll_id as PollId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| permanent("no such poll or recipient"))?;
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
        return Err(permanent("results or recipient missing"));
    };
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    Ok(Context {
        email,
        first_name,
        active: row.recipient_status == MembershipStatus::Active,
        title: row.title,
        question: row.question,
        community_name: row.community_name,
        subject_url: links.community_url(&subdomain, &format!("/subjects/{}#poll", row.subject)),
        register_url: links.community_url(&subdomain, "/decisions"),
        privacy_url: links.community_url(&subdomain, "/privacy"),
        outcome,
        results: FrozenResults {
            yes,
            no,
            abstain,
            voters: i64::from(voters),
            electors: i64::from(electors),
            turnout_percent: percent(yes.saturating_add(no).saturating_add(abstain), total),
        },
    })
}

fn recipient(context: &Context) -> Result<lettre::message::Mailbox, JobError> {
    context
        .email
        .parse()
        .map_err(|_| permanent("invalid address"))
}

/// Runs the `email.poll_certified` job (email 10).
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_poll_certified<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let context = context(db, links, &job).await?;
    if !context.active {
        tracing::info!("certified result email not sent: recipient left");
        return Ok(());
    }
    let proposal = paragraphs(&context.question);
    let mention = PollCertifiedMention {
        recipient_first_name: &context.first_name,
        title: &context.title,
        proposal: &proposal,
        adopted: context.outcome == PollOutcome::Adopted,
        outcome: outcome_label(context.outcome),
        results: &context.results,
        url: &context.subject_url,
        register_url: &context.register_url,
    };
    let message = poll_certified_email(
        recipient(&context)?,
        &context.community_name,
        &context.privacy_url,
        &mention,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.poll_not_certified` job (email 11), with the CS
/// members' reasons, unsigned.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_poll_not_certified<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let context = context(db, links, &job).await?;
    if !context.active {
        tracing::info!("not certified email not sent: recipient left");
        return Ok(());
    }
    let reasons = sqlx::query_scalar!(
        r#"select v.reason as "reason!"
           from cs_motion_votes v join cs_motions m on m.id = v.motion_id
           where m.poll_id = $1 and m.kind = 'poll_certification' and not v.approve
           order by v.cast_at"#,
        job.poll_id as PollId
    )
    .fetch_all(db)
    .await
    .map_err(retryable)?;
    let mention = PollNotCertifiedMention {
        recipient_first_name: &context.first_name,
        title: &context.title,
        reasons: &reasons,
        results: &context.results,
        url: &context.subject_url,
    };
    let message = poll_not_certified_email(
        recipient(&context)?,
        &context.community_name,
        &context.privacy_url,
        &mention,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.certification_reminder` job (email 09), unless the
/// motion was settled, or the recipient decided, left or is no longer on
/// the CS.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub(crate) async fn send_certification_reminder<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: PollEmail,
) -> Result<(), JobError> {
    let context = context(db, links, &job).await?;
    let motion = sqlx::query!(
        r#"select m.status as "status: CsMotionStatus", m.majority_required,
                  to_char((m.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  (select count(*) from cs_motion_votes v
                   where v.motion_id = m.id and v.approve) as "approvals!",
                  exists (select 1 from cs_motion_votes v
                          where v.motion_id = m.id and v.membership_id = $2) as "decided!",
                  exists (select 1 from cs_mandates c
                          where c.membership_id = $2 and c.ended_on is null) as "on_cs!"
           from cs_motions m
           where m.poll_id = $1 and m.kind = 'poll_certification'
           order by m.created_at desc
           limit 1"#,
        job.poll_id as PollId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| permanent("no certification motion"))?;
    if !context.active
        || !motion.on_cs
        || motion.decided
        || motion.status != CsMotionStatus::Pending
    {
        tracing::info!("certification reminder not sent: decided, settled or left");
        return Ok(());
    }
    let mention = CertificationReminderMention {
        recipient_first_name: &context.first_name,
        title: &context.title,
        last_day: &motion.last_day,
        approvals: motion.approvals,
        majority: i64::from(motion.majority_required),
        url: &context.subject_url,
    };
    let message = certification_reminder_email(
        recipient(&context)?,
        &context.community_name,
        &context.privacy_url,
        &mention,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
