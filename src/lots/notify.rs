//! Email 16, sent by the `email.tantiemes_changed` job: everything is read
//! from the history entry and the database at send time.

use serde::Deserialize;
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, LotId, MembershipId};
use crate::domain::subdomain::Subdomain;
use crate::history::CommunityEventId;
use crate::jobs::JobError;
use crate::jobs::job::{TantiemesAudience, TantiemesChangedEmail};
use crate::links::Links;
use crate::lots::list::display_name;
use crate::lots::weight::owner_weight_at;
use crate::mail::Mailer;
use crate::mail::templates::{TantiemesChange, TantiemesChangeAudience, tantiemes_changed_email};

/// The `data` of a `tantiemes_changed` history entry.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub(crate) struct TantiemesChangedData {
    pub(crate) lot_id: LotId,
    pub(crate) number: String,
    pub(crate) old: i32,
    pub(crate) new: i32,
    /// The community's total right after the change.
    pub(crate) total: i64,
}

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("tantiemes changed email: {error}"))
}

/// Runs the `email.tantiemes_changed` job. Nothing is sent if the
/// recipient is no longer an active member.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer
/// fails, or a permanent one if the history entry is missing or malformed.
pub async fn send_tantiemes_changed<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: TantiemesChangedEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select e.data, author.first_name as "author_first?", author.last_name as "author_last?",
                  c.name as community_name, c.subdomain,
                  recipient.email::text as "email?", m.status as "status: MembershipStatus"
           from community_events e
           join communities c on c.id = e.community_id
           left join users author on author.id = e.actor_user_id
           join memberships m on m.id = $3 and m.community_id = e.community_id
           join users recipient on recipient.id = m.user_id
           where e.id = $1 and e.community_id = $2 and e.kind = 'tantiemes_changed'"#,
        job.event_id as CommunityEventId,
        job.community_id as CommunityId,
        job.recipient as MembershipId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("tantiemes changed email: no such event".to_owned()))?;
    let Some(email) = row.email.filter(|_| row.status == MembershipStatus::Active) else {
        tracing::info!("tantiemes changed email not sent: recipient not active");
        return Ok(());
    };
    let data: TantiemesChangedData = serde_json::from_value(row.data)
        .map_err(|_| JobError::Permanent("tantiemes changed email: malformed event".to_owned()))?;

    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let lots_url = links.community_url(&subdomain, "/lots");
    let home_url = links.community_url(&subdomain, "/");
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let author = display_name(row.author_first.as_deref(), row.author_last.as_deref());
    let audience = match job.audience {
        TantiemesAudience::Cs => TantiemesChangeAudience::Cs {
            author: &author,
            total: data.total,
            lots_url: &lots_url,
        },
        TantiemesAudience::Owner => TantiemesChangeAudience::Owner {
            weight: owner_weight_at(
                db,
                job.community_id,
                job.recipient,
                OffsetDateTime::now_utc(),
            )
            .await
            .map_err(retryable)?
            .get(),
            home_url: &home_url,
        },
    };
    let change = TantiemesChange {
        lot_number: &data.number,
        old: data.old,
        new: data.new,
        audience,
    };
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("tantiemes changed email: invalid address".to_owned()))?;
    let message = tantiemes_changed_email(to, &row.community_name, &privacy_url, &change)
        .map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
