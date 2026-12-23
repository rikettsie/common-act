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
    /// Once closed: the CS certification, unless no CS member was in
    /// office at the closing.
    pub(crate) certification: Option<Certification>,
}

/// The CS certification of a closed poll, waiting or settled.
#[derive(Debug, Clone)]
pub(crate) struct Certification {
    pub(crate) majority: i16,
    pub(crate) cs_size: i16,
    /// The last day to certify, as « 12/01/2027 ».
    pub(crate) last_day: String,
    pub(crate) approvals: i64,
    /// Refusal reasons so far, unsigned.
    pub(crate) reasons: Vec<String>,
    /// When it was settled, as « 12/01/2027 ».
    pub(crate) settled_on: Option<String>,
    /// The viewer's own decision, as « Vous avez certifié ce résultat le … ».
    pub(crate) own_decision: Option<String>,
    /// Whether the viewer, on the CS, may still decide.
    pub(crate) viewer_may_decide: bool,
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

    /// « 1 certification sur les 2 nécessaires ».
    pub(crate) fn progress(&self) -> String {
        let noun = if self.approvals == 1 {
            "certification"
        } else {
            "certifications"
        };
        format!(
            "{} {noun} sur les {} nécessaires",
            self.approvals, self.majority
        )
    }
}

impl PollView {
    pub(crate) fn heading(&self) -> &'static str {
        match self.status {
            PollStatus::Open => "Scrutin ouvert",
            PollStatus::Closed => "Vote terminé",
            PollStatus::Certified => "Résultat certifié",
            PollStatus::NotCertified => "Vote non certifié",
        }
    }

    /// Whether it is open, or closed and waiting for the CS.
    pub(crate) fn is_running(&self) -> bool {
        match self.status {
            PollStatus::Open | PollStatus::Closed => true,
            PollStatus::Certified | PollStatus::NotCertified => false,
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

    /// « 2 foyers sur 3 ont voté », without the tantièmes: what the
    /// read-only link shows during the vote (0037).
    pub(crate) fn turnout(&self) -> String {
        let verb = if self.voters == 1 {
            "a voté"
        } else {
            "ont voté"
        };
        format!("{} sur {} {verb}", households(self.voters), self.electors)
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

/// The running poll of `subject` (open, or closed and waiting for the CS),
/// if any.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn running_poll(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
) -> Result<Option<PollView>, AppError> {
    poll_view(conn, community, subject, None, None, true).await
}

/// The latest poll of `subject`, settled or not, as the viewer sees it:
/// `household` is theirs (`None` outside any household), `cs_member` is
/// their membership if they are on the CS.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn latest_poll(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    household: Option<MembershipId>,
    cs_member: Option<MembershipId>,
) -> Result<Option<PollView>, AppError> {
    poll_view(conn, community, subject, household, cs_member, false).await
}

async fn poll_view(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    household: Option<MembershipId>,
    cs_member: Option<MembershipId>,
    running_only: bool,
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
                  p.outcome as "outcome: PollOutcome"
           from polls p
           where p.subject_id = $2 and (not $4 or p.status in ('open', 'closed'))
           order by p.opened_at desc
           limit 1"#,
        community as CommunityId,
        subject as SubjectId,
        household as Option<MembershipId>,
        running_only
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
        certification: certification_of(&mut *conn, row.id, cs_member).await?,
    }))
}

/// The latest certification motion of `poll`, as `cs_member` (the viewer,
/// if on the CS) sees it.
async fn certification_of(
    conn: &mut PgConnection,
    poll: PollId,
    cs_member: Option<MembershipId>,
) -> Result<Option<Certification>, AppError> {
    let Some(row) = sqlx::query!(
        r#"select m.id, m.majority_required, m.cs_size,
                  m.status = 'pending' as "pending!",
                  to_char((m.deadline at time zone 'Europe/Paris') - interval '1 day',
                          'DD/MM/YYYY') as "last_day!",
                  to_char(m.resolved_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as settled_on,
                  (select count(*) from cs_motion_votes v
                   where v.motion_id = m.id and v.approve) as "approvals!",
                  array(select v.reason from cs_motion_votes v
                        where v.motion_id = m.id and not v.approve and v.reason is not null
                        order by v.cast_at) as "reasons!",
                  own.approve as "own_approve?",
                  to_char(own.cast_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as own_on
           from cs_motions m
           left join cs_motion_votes own on own.motion_id = m.id and own.membership_id = $2
           where m.poll_id = $1 and m.kind = 'poll_certification'
           order by m.created_at desc
           limit 1"#,
        poll as PollId,
        cs_member as Option<MembershipId>
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    else {
        return Ok(None);
    };
    let own_decision = match (row.own_approve, row.own_on) {
        (Some(true), Some(on)) => Some(format!("Vous avez certifié ce résultat le {on}.")),
        (Some(false), Some(on)) => Some(format!(
            "Vous avez refusé de certifier ce résultat le {on}."
        )),
        _ => None,
    };
    Ok(Some(Certification {
        majority: row.majority_required,
        cs_size: row.cs_size,
        last_day: row.last_day,
        approvals: row.approvals,
        reasons: row.reasons,
        settled_on: row.settled_on,
        viewer_may_decide: cs_member.is_some() && row.pending && own_decision.is_none(),
        own_decision,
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

/// The poll section of a subject page: its latest poll, and whether the
/// viewer may open a new one or change the running one.
pub(crate) struct PollSection {
    pub(crate) poll: Option<PollView>,
    pub(crate) can_open: bool,
    pub(crate) can_edit: bool,
}

/// The poll section of `subject`, as `viewer` sees it: `household` is
/// theirs, `cs_member` their membership if they are on the CS.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn poll_section(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: crate::subjects::view::Viewer,
    subject: &crate::subjects::view::ShownSubject,
    household: Option<MembershipId>,
    cs_member: Option<MembershipId>,
) -> Result<PollSection, AppError> {
    let poll = latest_poll(conn, community, subject.id, household, cs_member).await?;
    Ok(PollSection {
        can_open: crate::polls::config::may_open(
            viewer,
            subject,
            poll.as_ref().is_some_and(PollView::is_running),
        ),
        can_edit: poll
            .as_ref()
            .is_some_and(|poll| crate::polls::config::may_edit(viewer, subject, poll.status)),
        poll,
    })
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
