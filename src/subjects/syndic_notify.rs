//! The handoff emails, sent by jobs (0032): email 12 to each Syndic
//! contact, with personal links created just before sending, and email 13
//! when the Syndic, or the CS for them, records a step.

use lettre::message::Mailbox;
use sqlx::PgPool;

use crate::domain::enums::{DecisionOutcome, MembershipStatus, SubjectStatus};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId, SyndicHandoffId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{ShownToSyndicEmail, SubjectEmail};
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::{
    HandoffBasis, HandoffMention, ShownToSyndicMention, SyndicUpdateMention, handoff_email,
    shown_to_syndic_email, syndic_update_email,
};
use crate::polls::notify::percent;
use crate::security::token::SecretToken;
use crate::settings::identity::paragraphs;
use crate::subjects::syndic_link::SYNDIC_LINK_PATH;
use crate::subjects::view::status_badge;

/// How long a Syndic link works, if the work is never reported done.
const SYNDIC_LINK_DAYS: i32 = 365;

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("handoff email: {error}"))
}

fn permanent(reason: &str) -> JobError {
    JobError::Permanent(format!("handoff email: {reason}"))
}

/// Runs the `email.handoff` job (email 12), unless the work was reported
/// done or the contact left meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_handoff<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.id as "user: UserId",
                  rm.status as "recipient_status: MembershipStatus",
                  h.id as "handoff: SyndicHandoffId", h.request_text, h.done_at is not null as "done!",
                  s.title, c.name as community_name, c.subdomain,
                  p.question as "question?", p.yes_weight, p.no_weight, p.abstain_weight,
                  p.total_weight,
                  to_char(p.certified_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as certified_on,
                  s.description, o.source as "outside_source?",
                  to_char(o.decided_on, 'DD/MM/YYYY') as outside_on,
                  array(select u.email::text from cs_mandates cm
                        join memberships mm on mm.id = cm.membership_id and mm.status = 'active'
                        join users u on u.id = mm.user_id
                        where cm.community_id = s.community_id and cm.ended_on is null
                        order by u.email) as "cs_emails!: Vec<String>"
           from syndic_handoffs h
           join subjects s on s.id = h.subject_id
           join communities c on c.id = s.community_id
           join memberships rm on rm.id = $3 and rm.community_id = s.community_id
           join users r on r.id = rm.user_id
           left join lateral (
               select * from polls where subject_id = s.id and status = 'certified'
               order by certified_at desc limit 1
           ) p on true
           left join outside_decisions o on o.subject_id = s.id
           where s.id = $1 and s.community_id = $2"#,
        job.subject_id as SubjectId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| permanent("no such handoff or recipient"))?;
    let Some(email) = row.email else {
        return Err(permanent("recipient without an address"));
    };
    if row.done || row.recipient_status != MembershipStatus::Active {
        tracing::info!("handoff email not sent: done, or contact left");
        return Ok(());
    }
    let token = syndic_link(db, &job, row.handoff, row.user).await?;
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let link = links.community_url(&subdomain, &format!("{SYNDIC_LINK_PATH}{}", token.expose()));
    let acknowledge_url = format!("{link}?action=acknowledge");
    let dossier_url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let done_url = format!("{link}?action=done");
    let (yes, no, abstain, total) = (
        row.yes_weight.unwrap_or(0),
        row.no_weight.unwrap_or(0),
        row.abstain_weight.unwrap_or(0),
        row.total_weight.unwrap_or(0),
    );
    // A decision taken outside the application has no poll: its text is the
    // subject's description, and its basis the recorded source.
    let proposal = match (&row.question, &row.outside_source) {
        (Some(question), _) => paragraphs(question),
        (None, Some(_)) => crate::subjects::rich_text::plain_paragraphs(&row.description),
        (None, None) => Vec::new(),
    };
    let basis = match (&row.outside_source, &row.outside_on) {
        (Some(source), Some(decided_on)) => HandoffBasis::Outside { source, decided_on },
        _ => HandoffBasis::Vote {
            certified_on: row.certified_on.as_deref().unwrap_or("?"),
            yes,
            no,
            abstain,
            turnout_percent: percent(yes.saturating_add(no).saturating_add(abstain), total),
        },
    };
    let request = paragraphs(&row.request_text);
    let mention = HandoffMention {
        community_name: &row.community_name,
        title: &row.title,
        proposal: &proposal,
        basis,
        request: &request,
        acknowledge_url: &acknowledge_url,
        done_url: &done_url,
        dossier_url: &dossier_url,
    };
    let reply_to = row
        .cs_emails
        .iter()
        .filter_map(|address| address.parse().ok())
        .collect();
    let to = email.parse().map_err(|_| permanent("invalid address"))?;
    let message = handoff_email(to, reply_to, &mention).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// A new personal link for the contact of `job` on `handoff`; the one sent
/// before, if still valid, stops working.
async fn syndic_link(
    db: &PgPool,
    job: &SubjectEmail,
    handoff: SyndicHandoffId,
    user: UserId,
) -> Result<SecretToken, JobError> {
    let token = SecretToken::generate().map_err(retryable)?;
    let token_hash = token.hash();
    let mut tx = db.begin().await.map_err(retryable)?;
    sqlx::query!(
        "update tokens set revoked_at = now()
         where purpose = 'syndic_action' and handoff_id = $1 and membership_id = $2
           and used_at is null and revoked_at is null",
        handoff as SyndicHandoffId,
        job.recipient as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    sqlx::query!(
        "insert into tokens (token_hash, purpose, user_id, community_id, membership_id, handoff_id,
                             expires_at)
         values ($1, 'syndic_action', $2, $3, $4, $5, now() + make_interval(days => $6))",
        token_hash.as_bytes(),
        user as UserId,
        job.community_id as CommunityId,
        job.recipient as MembershipId,
        handoff as SyndicHandoffId,
        SYNDIC_LINK_DAYS
    )
    .execute(&mut *tx)
    .await
    .map_err(retryable)?;
    tx.commit().await.map_err(retryable)?;
    Ok(token)
}

/// Runs the `email.syndic_acknowledged` job (email 13).
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_syndic_acknowledged<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    send_update(db, mailer, links, job, "syndic_acknowledged").await
}

/// Runs the `email.syndic_done` job (email 13, to every member).
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_syndic_done<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    send_update(db, mailer, links, job, "syndic_done").await
}

async fn send_update<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
    kind: &str,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as "first_name?",
                  rm.status as "recipient_status: MembershipStatus",
                  s.title, c.name as community_name, c.subdomain,
                  to_char(e.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "date!",
                  coalesce((e.data ->> 'comment')::boolean, false) as "with_comment!",
                  coalesce((e.data ->> 'recorded_by_cs')::boolean, false) as "recorded_by_cs!"
           from subjects s
           join communities c on c.id = s.community_id
           join memberships rm on rm.id = $3 and rm.community_id = s.community_id
           join users r on r.id = rm.user_id
           join lateral (
               select created_at, data from subject_events
               where subject_id = s.id and kind = $4
               order by id desc limit 1
           ) e on true
           where s.id = $1 and s.community_id = $2"#,
        job.subject_id as SubjectId,
        job.community_id as CommunityId,
        job.recipient as MembershipId,
        kind
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| permanent("no such step or recipient"))?;
    let (Some(email), Some(first_name)) = (row.email, row.first_name) else {
        return Err(permanent("recipient without an address or a name"));
    };
    if row.recipient_status != MembershipStatus::Active {
        tracing::info!("Syndic update email not sent: recipient left");
        return Ok(());
    }
    let done = kind == "syndic_done";
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = SyndicUpdateMention {
        recipient_first_name: &first_name,
        title: &row.title,
        date: &row.date,
        done,
        with_comment: row.with_comment,
        recorded_by_cs: row.recorded_by_cs,
        url: &url,
    };
    let to = email.parse().map_err(|_| permanent("invalid address"))?;
    let message =
        syndic_update_email(to, &row.community_name, &privacy_url, &mention).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.subject_shown_to_syndic` job (email 15): for
/// information, no action asked; replies reach the CS.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_shown_to_syndic<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: ShownToSyndicEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?",
                  rm.status as "recipient_status: MembershipStatus",
                  s.title, s.status as "status: SubjectStatus",
                  s.decision_outcome as "outcome: DecisionOutcome",
                  c.name as community_name, c.subdomain,
                  (select e.data ->> 'message' from subject_events e
                   where e.subject_id = s.id and e.kind = 'made_visible_to_syndic'
                   order by e.id desc limit 1) as message,
                  array(select u.email::text from cs_mandates cm
                        join memberships mm on mm.id = cm.membership_id and mm.status = 'active'
                        join users u on u.id = mm.user_id
                        where cm.community_id = s.community_id and cm.ended_on is null
                        order by u.email) as "cs_emails!: Vec<String>"
           from subjects s
           join communities c on c.id = s.community_id
           join memberships rm on rm.id = $3 and rm.community_id = s.community_id
           join users r on r.id = rm.user_id
           where s.id = $1 and s.community_id = $2"#,
        job.subject_id as SubjectId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| permanent("no such subject or recipient"))?;
    let Some(email) = row.email else {
        return Err(permanent("recipient without an address"));
    };
    if row.recipient_status != MembershipStatus::Active {
        tracing::info!("shown-to-Syndic email not sent: contact left");
        return Ok(());
    }
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let dossier_url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let status = status_badge(row.status, row.outcome).label;
    let mention = ShownToSyndicMention {
        community_name: &row.community_name,
        title: &row.title,
        status,
        message: row.message.as_deref(),
        dossier_url: &dossier_url,
    };
    let cs: Vec<Mailbox> = row
        .cs_emails
        .iter()
        .filter_map(|address| address.parse().ok())
        .collect();
    let to = email.parse().map_err(|_| permanent("invalid address"))?;
    let mut message = shown_to_syndic_email(to, cs.clone(), &mention).map_err(retryable)?;
    if job.copy_cs {
        message.cc = cs;
    }
    mailer.send(&message).await?;
    Ok(())
}
