//! The subject emails, sent by jobs: everything is read at send time, and
//! nothing is sent if the subject moved on meanwhile (validated before the
//! email to the CS went out, for instance).

use sqlx::PgPool;

use crate::domain::enums::{MembershipStatus, SubjectStatus, SubjectVisibility};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{SubjectEmail, SubjectReminderEmail};
use crate::links::Links;
use crate::lots::list::display_name;
use crate::mail::Mailer;
use crate::mail::templates::{
    SubjectAbandonedMention, SubjectMention, subject_abandoned_email, subject_opened_email,
    subject_pending_email, subject_reminder_email,
};
use crate::subjects::view::OVERDUE_AFTER_DAYS;

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("subject email: {error}"))
}

/// What a subject email needs, read at send time.
struct Context {
    email: String,
    recipient_first_name: String,
    author: String,
    date: String,
    title: String,
    visibility: SubjectVisibility,
    tags: Vec<String>,
    status: SubjectStatus,
    recipient_is_author: bool,
    community_name: String,
    subdomain: String,
}

impl Context {
    /// The title an email may show: none for a private subject.
    fn shown_title(&self) -> Option<&str> {
        match self.visibility {
            SubjectVisibility::Public => Some(&self.title),
            SubjectVisibility::Private => None,
        }
    }

    /// The tags an email may show: none for a private subject.
    fn shown_tags(&self) -> &[String] {
        match self.visibility {
            SubjectVisibility::Public => &self.tags,
            SubjectVisibility::Private => &[],
        }
    }
}

async fn context(db: &PgPool, job: SubjectEmail) -> Result<Option<Context>, JobError> {
    let row = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as recipient_first_name,
                  rm.status as "recipient_status: MembershipStatus",
                  a.first_name as author_first, a.last_name as author_last,
                  to_char(s.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "date!",
                  s.title, s.status as "status: SubjectStatus",
                  s.visibility as "visibility: SubjectVisibility",
                  array(select t.name::text from subject_tags st join tags t on t.id = st.tag_id
                        where st.subject_id = s.id order by t.name) as "tags!",
                  (s.author_membership_id = rm.id) as "recipient_is_author!",
                  c.name as community_name, c.subdomain
           from subjects s
           join communities c on c.id = s.community_id
           join memberships am on am.id = s.author_membership_id
           join users a on a.id = am.user_id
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
    .ok_or_else(|| JobError::Permanent("subject email: no such subject or recipient".to_owned()))?;
    let (Some(email), Some(first_name)) = (row.email, row.recipient_first_name) else {
        return Ok(None);
    };
    if row.recipient_status != MembershipStatus::Active {
        return Ok(None);
    }
    Ok(Some(Context {
        email,
        recipient_first_name: first_name,
        author: display_name(row.author_first.as_deref(), row.author_last.as_deref()),
        date: row.date,
        title: row.title,
        visibility: row.visibility,
        tags: row.tags,
        status: row.status,
        recipient_is_author: row.recipient_is_author,
        community_name: row.community_name,
        subdomain: row.subdomain,
    }))
}

/// Runs the `email.subject_pending` job (email 04), unless the subject is
/// no longer pending.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_subject_pending<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    let Some(context) = context(db, job).await? else {
        tracing::info!("subject email not sent: recipient not active");
        return Ok(());
    };
    if context.status != SubjectStatus::Pending {
        tracing::info!("subject email not sent: the subject is no longer pending");
        return Ok(());
    }
    let subdomain = Subdomain::from_host_label(&context.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = SubjectMention {
        recipient_first_name: &context.recipient_first_name,
        author: &context.author,
        date: &context.date,
        title: context.shown_title(),
        url: &url,
        tags: context.shown_tags(),
    };
    let to = context
        .email
        .parse()
        .map_err(|_| JobError::Permanent("subject email: invalid address".to_owned()))?;
    let message = subject_pending_email(to, &context.community_name, &privacy_url, &mention)
        .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.subject_opened` job (email 05): the short variant for
/// the subject's author, the full one for every other member.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_subject_opened<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    let Some(context) = context(db, job).await? else {
        tracing::info!("subject email not sent: recipient not active");
        return Ok(());
    };
    let subdomain = Subdomain::from_host_label(&context.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = SubjectMention {
        recipient_first_name: &context.recipient_first_name,
        author: &context.author,
        date: &context.date,
        title: context.shown_title(),
        url: &url,
        tags: context.shown_tags(),
    };
    let to = context
        .email
        .parse()
        .map_err(|_| JobError::Permanent("subject email: invalid address".to_owned()))?;
    let message = subject_opened_email(
        to,
        &context.community_name,
        &privacy_url,
        &mention,
        context.recipient_is_author,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.subject_reminder` job (email 09), unless the subject
/// was validated or withdrawn meanwhile.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_subject_reminder<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    reminder: SubjectReminderEmail,
) -> Result<(), JobError> {
    let job = reminder.subject;
    let Some(context) = context(db, job).await? else {
        tracing::info!("subject email not sent: recipient not active");
        return Ok(());
    };
    if context.status != SubjectStatus::Pending {
        tracing::info!("subject reminder not sent: the subject is no longer pending");
        return Ok(());
    }
    let subdomain = Subdomain::from_host_label(&context.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = SubjectMention {
        recipient_first_name: &context.recipient_first_name,
        author: &context.author,
        date: &context.date,
        title: context.shown_title(),
        url: &url,
        tags: context.shown_tags(),
    };
    let to = context
        .email
        .parse()
        .map_err(|_| JobError::Permanent("subject email: invalid address".to_owned()))?;
    let message = subject_reminder_email(
        to,
        &context.community_name,
        &privacy_url,
        &mention,
        reminder.days_waiting,
        OVERDUE_AFTER_DAYS,
    )
    .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}

/// Runs the `email.subject_abandoned` job: tells the author why the CS
/// abandoned their subject, unless it was not abandoned after all.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_subject_abandoned<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: SubjectEmail,
) -> Result<(), JobError> {
    let Some(context) = context(db, job).await? else {
        tracing::info!("subject email not sent: recipient not active");
        return Ok(());
    };
    if context.status != SubjectStatus::Abandoned {
        tracing::info!("abandonment email not sent: subject not abandoned");
        return Ok(());
    }
    let reason = sqlx::query_scalar!(
        r#"select abandon_reason as "reason!" from subjects where id = $1"#,
        job.subject_id as SubjectId
    )
    .fetch_one(db)
    .await
    .map_err(retryable)?;
    let subdomain = Subdomain::from_host_label(&context.subdomain).map_err(retryable)?;
    let url = links.community_url(&subdomain, &format!("/subjects/{}", job.subject_id));
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let mention = SubjectAbandonedMention {
        recipient_first_name: &context.recipient_first_name,
        title: context.shown_title(),
        reason: &reason,
        url: &url,
    };
    let to = context
        .email
        .parse()
        .map_err(|_| JobError::Permanent("subject email: invalid address".to_owned()))?;
    let message = subject_abandoned_email(to, &context.community_name, &privacy_url, &mention)
        .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
