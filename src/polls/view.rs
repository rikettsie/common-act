//! A subject's current poll, as its page shows it.

use sqlx::PgConnection;

use crate::domain::enums::PollStatus;
use crate::domain::ids::{CommunityId, SubjectId};
use crate::error::AppError;
use crate::settings::identity::paragraphs;

/// The poll still running on a subject (open, or closed and waiting for
/// the CS), as the subject page shows it.
#[derive(Debug, Clone)]
pub(crate) struct PollView {
    pub(crate) question: Vec<String>,
    pub(crate) status: PollStatus,
    /// The last day to vote, as « 12/01/2027 ».
    pub(crate) last_day: String,
    pub(crate) anonymous: bool,
    /// Households called to vote, and their tantièmes.
    pub(crate) electors: i64,
    pub(crate) electors_weight: i64,
    /// Owners holding lots, joined or not.
    pub(crate) owners: i64,
}

impl PollView {
    pub(crate) fn heading(&self) -> &'static str {
        match self.status {
            PollStatus::Open => "Scrutin ouvert",
            PollStatus::Closed => "Scrutin clos, en attente de certification",
            PollStatus::Certified | PollStatus::NotCertified => "Scrutin",
        }
    }

    /// « 3 foyers appelés à voter sur 4 propriétaires, soit 600 tantièmes ».
    pub(crate) fn electorate(&self) -> String {
        let households = if self.electors == 1 {
            "foyer appelé"
        } else {
            "foyers appelés"
        };
        let owners = if self.owners == 1 {
            "propriétaire"
        } else {
            "propriétaires"
        };
        format!(
            "{} {households} à voter sur {} {owners}, soit {} tantièmes",
            self.electors, self.owners, self.electors_weight
        )
    }
}

/// The running poll of `subject`, if any.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn running_poll(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<Option<PollView>, AppError> {
    let row = sqlx::query!(
        r#"select p.question, p.status as "status: PollStatus",
                  p.is_anonymous,
                  to_char((p.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  (select count(*) from poll_electors e where e.poll_id = p.id) as "electors!",
                  (select coalesce(sum(e.weight), 0) from poll_electors e
                   where e.poll_id = p.id)::bigint as "electors_weight!",
                  (select count(distinct o.owner_membership_id) from lot_ownerships o
                   where o.community_id = $1 and o.valid_during @> now()) as "owners!"
           from polls p
           where p.subject_id = $2 and p.status in ('open', 'closed')"#,
        community as CommunityId,
        subject as SubjectId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| PollView {
        question: paragraphs(&row.question),
        status: row.status,
        last_day: row.last_day,
        anonymous: row.is_anonymous,
        electors: row.electors,
        electors_weight: row.electors_weight,
        owners: row.owners,
    }))
}
