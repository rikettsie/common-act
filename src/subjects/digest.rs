//! The daily comment digest (0035, email 14). From 19:00 in Paris, the
//! sweeper queues one digest per member who wants it; the job reads, at
//! send time, how many comments others posted since the last digest on the
//! subjects the member can see, the thread with the Syndic included. It
//! never carries a comment's text, an author's name or a private title, and
//! nothing is sent when nothing is new.

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use crate::domain::enums::{MembershipStatus, SubjectVisibility};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::domain::subdomain::Subdomain;
use crate::jobs::JobError;
use crate::jobs::job::{Job, enqueue_job};
use crate::links::Links;
use crate::mail::Mailer;
use crate::mail::templates::{DigestItem, DigestMention, digest_email};

/// Payload of the `email.comment_digest` job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestEmail {
    /// The community.
    pub community_id: CommunityId,
    /// Who receives it.
    pub recipient: MembershipId,
    /// The day it covers up to 19:00 in Paris, as `2026-12-22`.
    pub day: String,
}

/// Queues today's digest for every active owner and co-member who wants
/// it, from 19:00 in Paris; once per person and day.
///
/// # Errors
///
/// Returns the database error.
pub async fn queue_digests(
    conn: &mut PgConnection,
    now: time::OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let due = sqlx::query!(
        r#"select m.id as "recipient: MembershipId", m.community_id as "community: CommunityId",
                  (($1::timestamptz at time zone 'Europe/Paris')::date)::text as "day!"
           from memberships m
           where m.status = 'active' and m.role in ('owner', 'co_member') and m.digest_enabled
             and ($1::timestamptz at time zone 'Europe/Paris')::time >= time '19:00'
             and coalesce(m.digest_sent_up_to, '-infinity'::timestamptz)
                 < ((($1::timestamptz at time zone 'Europe/Paris')::date + time '19:00')
                    at time zone 'Europe/Paris')"#,
        now
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut queued = 0;
    for digest in due {
        let dedup = format!("digest:{}:{}", digest.recipient, digest.day);
        let job = Job::CommentDigestEmail(DigestEmail {
            community_id: digest.community,
            recipient: digest.recipient,
            day: digest.day,
        });
        if enqueue_job(&mut *conn, &job, Some(&dedup)).await?.is_some() {
            queued += 1;
        }
    }
    Ok(queued)
}

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("digest email: {error}"))
}

/// Runs the `email.comment_digest` job: sends the digest if there is
/// something new, and in any case moves the member's digest mark to 19:00
/// that day, so no comment counts twice.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer fails.
pub async fn send_digest<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: DigestEmail,
) -> Result<(), JobError> {
    let member = sqlx::query!(
        r#"select r.email::text as "email?", r.first_name as "first_name?",
                  m.status as "status: MembershipStatus", m.digest_enabled,
                  exists (select 1 from cs_mandates c
                          where c.membership_id = m.id and c.ended_on is null) as "is_cs!",
                  c.name as community_name, c.subdomain
           from memberships m
           join users r on r.id = m.user_id
           join communities c on c.id = m.community_id
           where m.id = $1 and m.community_id = $2"#,
        job.recipient as MembershipId,
        job.community_id as CommunityId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("digest email: no such member".to_owned()))?;
    let items = if member.status == MembershipStatus::Active && member.digest_enabled {
        new_comments(db, &job, member.is_cs).await?
    } else {
        Vec::new()
    };
    if let (false, Some(email), Some(first_name)) =
        (items.is_empty(), member.email, member.first_name)
    {
        let subdomain = Subdomain::from_host_label(&member.subdomain).map_err(retryable)?;
        let shown: Vec<DigestItem> = items
            .into_iter()
            .map(|item| DigestItem {
                title: match item.visibility {
                    SubjectVisibility::Public => Some(item.title),
                    SubjectVisibility::Private => None,
                },
                count: item.count,
                url: links.community_url(&subdomain, &format!("/subjects/{}", item.subject)),
            })
            .collect();
        let mention = DigestMention {
            recipient_first_name: &first_name,
            items: &shown,
            settings_url: &links.community_url(&subdomain, "/household#digest"),
        };
        let to = email
            .parse()
            .map_err(|_| JobError::Permanent("digest email: invalid address".to_owned()))?;
        let privacy_url = links.community_url(&subdomain, "/privacy");
        let message =
            digest_email(to, &member.community_name, &privacy_url, &mention).map_err(retryable)?;
        mailer.send(&message).await?;
    }
    sqlx::query!(
        "update memberships
         set digest_sent_up_to = greatest(
             coalesce(digest_sent_up_to, '-infinity'::timestamptz),
             (($1::date + time '19:00') at time zone 'Europe/Paris'))
         where id = $2",
        job.day.as_str() as &str,
        job.recipient as MembershipId
    )
    .execute(db)
    .await
    .map_err(retryable)?;
    Ok(())
}

/// A subject with new comments for the recipient.
struct NewComments {
    subject: SubjectId,
    title: String,
    visibility: SubjectVisibility,
    count: i64,
}

/// The subjects the recipient of `job` can see, with how many comments
/// others posted on them since the last digest (or since joining) up to
/// 19:00 that day; deleted and hidden comments do not count. The same
/// visibility rule as the subject page.
async fn new_comments(
    db: &PgPool,
    job: &DigestEmail,
    is_cs: bool,
) -> Result<Vec<NewComments>, JobError> {
    let rows = sqlx::query!(
        r#"select s.id as "subject: SubjectId", s.title,
                  s.visibility as "visibility: SubjectVisibility", count(*) as "count!"
           from comments c
           join subjects s on s.id = c.subject_id
           join memberships m on m.id = $2
           where s.community_id = $1
             and c.author_membership_id <> $2
             and c.deleted_at is null and c.hidden_reason is null
             and c.created_at > coalesce(m.digest_sent_up_to, m.joined_at)
             and c.created_at <= (($3::date + time '19:00') at time zone 'Europe/Paris')
             and (s.opened_at is not null or s.author_membership_id = $2 or $4)
             and (s.visibility = 'public' or s.author_membership_id = $2 or $4
                  or exists (select 1 from subject_participants p
                             where p.subject_id = s.id and p.membership_id = $2))
           group by s.id
           order by max(c.created_at) desc"#,
        job.community_id as CommunityId,
        job.recipient as MembershipId,
        job.day.as_str() as &str,
        is_cs
    )
    .fetch_all(db)
    .await
    .map_err(retryable)?;
    Ok(rows
        .into_iter()
        .map(|row| NewComments {
            subject: row.subject,
            title: row.title,
            visibility: row.visibility,
            count: row.count,
        })
        .collect())
}
