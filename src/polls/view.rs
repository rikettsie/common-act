//! A subject's current poll, as its page shows it: the proposal, who is
//! called to vote, participation, partial results on demand, the viewer's
//! household vote and, unless names are hidden, who voted what.

use sqlx::PgConnection;

use crate::domain::enums::{PollOutcome, PollStatus, VoteChoice};
use crate::domain::ids::{CommunityId, MembershipId, PollId, SubjectId};
use crate::error::AppError;
use crate::lots::list::display_name;
use crate::polls::close::outcome_label;
use crate::settings::identity::paragraphs;

/// How a choice reads.
pub(crate) fn choice_label(choice: VoteChoice) -> &'static str {
    match choice {
        VoteChoice::Yes => "Oui",
        VoteChoice::No => "Non",
        VoteChoice::Abstain => "Abstention",
    }
}

/// « 1 foyer », « 2 foyers ».
fn households(count: i64) -> String {
    if count == 1 {
        "1 foyer".to_owned()
    } else {
        format!("{count} foyers")
    }
}

/// « Foyer d'Alice Martin », « Foyer de Bob Durand ».
fn household_of(name: &str) -> String {
    let elided = name
        .chars()
        .next()
        .is_some_and(|first| "AEIOUYÀÂÉÈÊÎÏÔÛÜaeiouyàâéèêîïôûüHh".contains(first));
    if elided {
        format!("Foyer d'{name}")
    } else {
        format!("Foyer de {name}")
    }
}

/// One choice's total in the partial results.
#[derive(Debug, Clone)]
pub(crate) struct Tally {
    pub(crate) label: &'static str,
    pub(crate) weight: i64,
    pub(crate) households: i64,
}

impl Tally {
    /// « Oui : 300 tantièmes (1 foyer) ».
    pub(crate) fn line(&self) -> String {
        format!(
            "{} : {} tantièmes ({})",
            self.label,
            self.weight,
            households(self.households)
        )
    }
}

/// A household's vote, as shown to all when names are visible.
#[derive(Debug, Clone)]
pub(crate) struct Ballot {
    /// « Foyer d'Alice Martin ».
    pub(crate) household: String,
    pub(crate) choice: &'static str,
    pub(crate) cast_by: String,
}

/// The viewer's household vote.
#[derive(Debug, Clone)]
pub(crate) struct OwnBallot {
    pub(crate) choice: &'static str,
    pub(crate) cast_by: String,
    pub(crate) cast_on: String,
}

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
    /// Households that voted, and their tantièmes.
    pub(crate) voters: i64,
    pub(crate) voters_weight: i64,
    pub(crate) tallies: Vec<Tally>,
    /// Who voted what: empty when names are hidden.
    pub(crate) ballots: Vec<Ballot>,
    /// Whether the viewer's household is called to vote.
    pub(crate) household_called: bool,
    pub(crate) own: Option<OwnBallot>,
    /// Whether the viewer may vote now: called, and before the deadline.
    pub(crate) can_vote: bool,
    /// Once closed: the provisional outcome, as « proposition adoptée ».
    pub(crate) outcome: Option<&'static str>,
    /// Once closed: who must certify and until when, unless no CS member
    /// was in office at the closing.
    pub(crate) certification: Option<Certification>,
}

/// The certification a closed poll waits for.
#[derive(Debug, Clone)]
pub(crate) struct Certification {
    pub(crate) majority: i16,
    pub(crate) cs_size: i16,
    /// The last day to certify, as « 12/01/2027 ».
    pub(crate) last_day: String,
}

impl Certification {
    /// « 1 membre sur 1 », « 3 membres sur 5 ».
    pub(crate) fn majority_of(&self) -> String {
        let members = if self.majority == 1 {
            "membre"
        } else {
            "membres"
        };
        format!("{} {members} sur {}", self.majority, self.cs_size)
    }
}

impl PollView {
    pub(crate) fn heading(&self) -> &'static str {
        match self.status {
            PollStatus::Open => "Scrutin ouvert",
            PollStatus::Closed => "Vote terminé",
            PollStatus::Certified | PollStatus::NotCertified => "Scrutin",
        }
    }

    /// « 3 foyers appelés à voter sur 4 propriétaires, soit 600 tantièmes ».
    pub(crate) fn electorate(&self) -> String {
        let called = if self.electors == 1 {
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
            "{} {called} à voter sur {} {owners}, soit {} tantièmes",
            self.electors, self.owners, self.electors_weight
        )
    }

    /// Whether `label` is the viewer's household current choice.
    pub(crate) fn is_current_choice(&self, label: &str) -> bool {
        self.own.as_ref().is_some_and(|own| own.choice == label)
    }

    /// « 2 foyers sur 3 ont voté, soit 500 tantièmes sur 600 ».
    pub(crate) fn participation(&self) -> String {
        let verb = if self.voters == 1 {
            "a voté"
        } else {
            "ont voté"
        };
        format!(
            "{} sur {} {verb}, soit {} tantièmes sur {}",
            households(self.voters),
            self.electors,
            self.voters_weight,
            self.electors_weight
        )
    }
}

/// The running poll of `subject`, if any, as `household` (the viewer's,
/// `None` for someone outside any household) sees it.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn running_poll(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    household: Option<MembershipId>,
) -> Result<Option<PollView>, AppError> {
    let Some(row) = sqlx::query!(
        r#"select p.id as "id: PollId", p.question, p.status as "status: PollStatus",
                  p.is_anonymous, p.deadline > now() as "before_deadline!",
                  to_char((p.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  (select count(*) from poll_electors e where e.poll_id = p.id) as "electors!",
                  (select coalesce(sum(e.weight), 0) from poll_electors e
                   where e.poll_id = p.id)::bigint as "electors_weight!",
                  (select count(distinct o.owner_membership_id) from lot_ownerships o
                   where o.community_id = $1 and o.valid_during @> now()) as "owners!",
                  exists (select 1 from poll_electors e
                          where e.poll_id = p.id and e.owner_membership_id = $3) as "called!",
                  p.outcome as "outcome: PollOutcome",
                  m.majority_required as "majority?", m.cs_size as "cs_size?",
                  to_char((m.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as certification_last_day
           from polls p
           left join cs_motions m on m.poll_id = p.id and m.status = 'pending'
           where p.subject_id = $2 and p.status in ('open', 'closed')"#,
        community as CommunityId,
        subject as SubjectId,
        household as Option<MembershipId>
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok(None);
    };
    let tallies = tallies_of(&mut *conn, row.id).await?;
    let ballots = if row.is_anonymous {
        Vec::new()
    } else {
        ballots_of(&mut *conn, row.id).await?
    };
    let own = match household {
        Some(household) => own_ballot(&mut *conn, row.id, household).await?,
        None => None,
    };
    Ok(Some(PollView {
        question: paragraphs(&row.question),
        status: row.status,
        last_day: row.last_day,
        anonymous: row.is_anonymous,
        electors: row.electors,
        electors_weight: row.electors_weight,
        owners: row.owners,
        voters: tallies.iter().map(|tally| tally.households).sum(),
        voters_weight: tallies.iter().map(|tally| tally.weight).sum(),
        tallies,
        ballots,
        household_called: row.called,
        own,
        can_vote: row.called && row.status == PollStatus::Open && row.before_deadline,
        outcome: row.outcome.map(outcome_label),
        certification: match (row.majority, row.cs_size, row.certification_last_day) {
            (Some(majority), Some(cs_size), Some(last_day)) => Some(Certification {
                majority,
                cs_size,
                last_day,
            }),
            _ => None,
        },
    }))
}

/// Yes, no and abstain, in tantièmes and households.
async fn tallies_of(conn: &mut PgConnection, poll: PollId) -> Result<Vec<Tally>, AppError> {
    let rows = sqlx::query!(
        r#"select v.choice as "choice: VoteChoice",
                  coalesce(sum(e.weight), 0)::bigint as "weight!", count(*) as "households!"
           from poll_votes v
           join poll_electors e on e.poll_id = v.poll_id
                                and e.owner_membership_id = v.owner_membership_id
           where v.poll_id = $1
           group by v.choice"#,
        poll as PollId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok([VoteChoice::Yes, VoteChoice::No, VoteChoice::Abstain]
        .into_iter()
        .map(|choice| {
            let row = rows.iter().find(|row| row.choice == choice);
            Tally {
                label: choice_label(choice),
                weight: row.map_or(0, |row| row.weight),
                households: row.map_or(0, |row| row.households),
            }
        })
        .collect())
}

/// Every household's vote and who cast it, by household name.
async fn ballots_of(conn: &mut PgConnection, poll: PollId) -> Result<Vec<Ballot>, AppError> {
    let rows = sqlx::query!(
        r#"select v.choice as "choice: VoteChoice",
                  ou.first_name as owner_first, ou.last_name as owner_last,
                  cu.first_name as caster_first, cu.last_name as caster_last
           from poll_votes v
           join memberships om on om.id = v.owner_membership_id
           join users ou on ou.id = om.user_id
           join memberships cm on cm.id = v.cast_by_membership_id
           join users cu on cu.id = cm.user_id
           where v.poll_id = $1
           order by ou.last_name, ou.first_name"#,
        poll as PollId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| Ballot {
            household: household_of(&display_name(
                row.owner_first.as_deref(),
                row.owner_last.as_deref(),
            )),
            choice: choice_label(row.choice),
            cast_by: display_name(row.caster_first.as_deref(), row.caster_last.as_deref()),
        })
        .collect())
}

/// `household`'s vote on `poll`, if it voted.
async fn own_ballot(
    conn: &mut PgConnection,
    poll: PollId,
    household: MembershipId,
) -> Result<Option<OwnBallot>, AppError> {
    let row = sqlx::query!(
        r#"select v.choice as "choice: VoteChoice", u.first_name, u.last_name,
                  to_char(v.cast_at at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as "cast_on!"
           from poll_votes v
           join memberships m on m.id = v.cast_by_membership_id
           join users u on u.id = m.user_id
           where v.poll_id = $1 and v.owner_membership_id = $2"#,
        poll as PollId,
        household as MembershipId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(row.map(|row| OwnBallot {
        choice: choice_label(row.choice),
        cast_by: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        cast_on: row.cast_on,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_household_name_elides_before_a_vowel() {
        assert_eq!(household_of("Alice Martin"), "Foyer d'Alice Martin");
        assert_eq!(household_of("Élodie Roux"), "Foyer d'Élodie Roux");
        assert_eq!(household_of("Bob Durand"), "Foyer de Bob Durand");
    }
}
