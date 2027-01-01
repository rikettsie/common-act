//! Where a subject stands (0024): the progress bar under its title, and its
//! history, one French sentence per event.
//!
//! The history stores identifiers only; names are looked up when shown.
//! Events whose sentence comes with a later ticket (polls, certification,
//! handover…) show as « Autre événement » rather than break the page.

use std::collections::HashMap;

use serde_json::Value;
use sqlx::PgConnection;

use crate::domain::enums::{DecisionOutcome, SubjectStatus, SubjectVisibility};
use crate::domain::ids::{MembershipId, SubjectId, TagId};
use crate::error::AppError;
use crate::lots::list::display_name;

/// Where a step of the progress bar stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepState {
    Done,
    Current,
    Upcoming,
    /// The end of a path cut short: rejected, abandoned or withdrawn.
    Ending,
}

impl StepState {
    /// The CSS class, also read by the tests.
    pub(crate) fn class(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Current => "current",
            Self::Upcoming => "upcoming",
            Self::Ending => "ending",
        }
    }

    /// What a screen reader says besides the label.
    pub(crate) fn spoken(self) -> &'static str {
        match self {
            Self::Done => "étape franchie",
            Self::Current => "étape en cours",
            Self::Upcoming => "étape à venir",
            Self::Ending => "fin du parcours",
        }
    }

    /// The sign before the label: a check for a reached step, a cross for
    /// the end of a path cut short.
    pub(crate) fn mark(self) -> &'static str {
        match self {
            Self::Done | Self::Current => "✓",
            Self::Ending => "✕",
            Self::Upcoming => "",
        }
    }

    pub(crate) fn is_current(self) -> bool {
        match self {
            Self::Current | Self::Ending => true,
            Self::Done | Self::Upcoming => false,
        }
    }
}

/// A step of the progress bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) label: &'static str,
    pub(crate) state: StepState,
    /// When it was reached, as « 12/06/2026 ».
    pub(crate) date: Option<String>,
}

/// What the progress bar is drawn from.
#[derive(Debug, Clone, Default)]
pub(crate) struct Milestones {
    pub(crate) proposed_on: String,
    pub(crate) opened_on: Option<String>,
    pub(crate) closed_on: Option<String>,
    pub(crate) handed_on: Option<String>,
    pub(crate) acknowledged_on: Option<String>,
    pub(crate) done_on: Option<String>,
    /// When a decision taken outside the application was carried out
    /// without the Syndic (0053).
    pub(crate) done_outside_on: Option<String>,
}

const PATH: [&str; 6] = [
    "En attente de validation",
    "Ouvert",
    "Décidé",
    "Transmis au Syndic",
    "Pris en compte",
    "Réalisé",
];

/// The progress bar of a subject: its path (two steps for a private
/// subject, which has no poll), each step done, current or to come; a path
/// cut short ends on a distinct last step instead.
pub(crate) fn progress(
    status: SubjectStatus,
    visibility: SubjectVisibility,
    outcome: Option<DecisionOutcome>,
    milestones: &Milestones,
) -> Vec<Step> {
    let dates = [
        Some(milestones.proposed_on.clone()),
        milestones.opened_on.clone(),
        milestones.closed_on.clone(),
        milestones.handed_on.clone(),
        milestones.acknowledged_on.clone(),
        milestones.done_on.clone(),
    ];
    let path_length = match visibility {
        SubjectVisibility::Public => PATH.len(),
        SubjectVisibility::Private => 2,
    };
    let reached = |count: usize| -> Vec<Step> {
        PATH.iter()
            .zip(dates.iter())
            .take(count)
            .map(|(label, date)| Step {
                label,
                state: StepState::Done,
                date: date.clone(),
            })
            .collect()
    };
    let ending = |mut steps: Vec<Step>, label: &'static str| {
        steps.push(Step {
            label,
            state: StepState::Ending,
            date: milestones.closed_on.clone(),
        });
        steps
    };
    // Carried out without the Syndic: decided, then done, no Syndic step.
    if let (SubjectStatus::Decided, Some(DecisionOutcome::Adopted), Some(done_on)) =
        (status, outcome, &milestones.done_outside_on)
    {
        let mut steps = reached(3);
        steps.push(Step {
            label: PATH[5],
            state: StepState::Done,
            date: Some(done_on.clone()),
        });
        return steps;
    }
    let current = match status {
        SubjectStatus::Pending => 0,
        SubjectStatus::Open => 1,
        SubjectStatus::Decided => match outcome {
            Some(DecisionOutcome::Rejected) => return ending(reached(2), "Décidé : rejeté"),
            Some(DecisionOutcome::Adopted) | None => 2,
        },
        SubjectStatus::HandedToSyndic => 3,
        SubjectStatus::Acknowledged => 4,
        SubjectStatus::Done => 5,
        SubjectStatus::Closed => return ending(reached(2), "Clos"),
        SubjectStatus::Abandoned => {
            let before = if milestones.opened_on.is_some() { 2 } else { 1 };
            return ending(reached(before), "Abandonné");
        }
        SubjectStatus::Withdrawn => return ending(reached(1), "Retiré par son auteur"),
    };
    PATH.iter()
        .zip(dates)
        .take(path_length)
        .enumerate()
        .map(|(index, (label, date))| {
            let state = match index.cmp(&current) {
                std::cmp::Ordering::Less => StepState::Done,
                std::cmp::Ordering::Equal => StepState::Current,
                std::cmp::Ordering::Greater => StepState::Upcoming,
            };
            Step {
                label,
                date: if state == StepState::Upcoming {
                    None
                } else {
                    date
                },
                state,
            }
        })
        .collect()
}

/// A Syndic step, noting when the CS recorded it for them.
fn syndic_step(sentence: &str, data: &Value) -> String {
    let noted = if data.get("recorded_by_cs").and_then(Value::as_bool) == Some(true) {
        format!("{sentence}, noté par le conseil syndical")
    } else {
        sentence.to_owned()
    };
    match text(data, "on") {
        Some(on) => format!("{noted} (le {})", french_date(on)),
        None => noted,
    }
}

/// The milestones of `subject`, its outcome, from the subject and its
/// history.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn milestones_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<(Option<DecisionOutcome>, Milestones), AppError> {
    let row = sqlx::query!(
        r#"select s.decision_outcome as "outcome: DecisionOutcome",
                  to_char(s.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "proposed_on!",
                  to_char(s.opened_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as opened_on,
                  to_char(s.closed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as closed_on,
                  to_char(h.handed_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as handed_on,
                  to_char(h.acknowledged_at at time zone 'Europe/Paris', 'DD/MM/YYYY')
                      as acknowledged_on,
                  to_char(h.done_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as done_on,
                  to_char(oc.done_on, 'DD/MM/YYYY') as done_outside_on
           from subjects s
           left join syndic_handoffs h on h.subject_id = s.id
           left join outside_decision_completions oc on oc.subject_id = s.id
           where s.id = $1"#,
        subject as SubjectId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok((
        row.outcome,
        Milestones {
            proposed_on: row.proposed_on,
            opened_on: row.opened_on,
            closed_on: row.closed_on,
            handed_on: row.handed_on,
            acknowledged_on: row.acknowledged_on,
            done_on: row.done_on,
            done_outside_on: row.done_outside_on,
        },
    ))
}

/// An entry of the history.
#[derive(Debug, Clone)]
pub(crate) struct HistoryEntry {
    pub(crate) date: String,
    pub(crate) sentence: String,
    /// Who did it: a member's name, « le Syndic », or none.
    pub(crate) actor: Option<String>,
}

/// Names of the memberships and tags the history refers to.
#[derive(Debug, Default)]
struct Names {
    members: HashMap<String, String>,
    tags: HashMap<String, String>,
}

impl Names {
    fn member(&self, data: &Value) -> String {
        text(data, "membership_id")
            .and_then(|id| self.members.get(id))
            .cloned()
            .unwrap_or_else(|| "une personne".to_owned())
    }

    fn tag(&self, data: &Value) -> String {
        text(data, "tag_id")
            .and_then(|id| self.tags.get(id))
            .cloned()
            .unwrap_or_else(|| "?".to_owned())
    }
}

fn text<'a>(data: &'a Value, key: &str) -> Option<&'a str> {
    data.get(key).and_then(Value::as_str)
}

/// « 12/06/2026 » from « 2026-06-12 ».
fn french_date(iso: &str) -> String {
    let mut parts = iso.split('-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(year), Some(month), Some(day)) => format!("{day}/{month}/{year}"),
        _ => iso.to_owned(),
    }
}

/// The sentence for an event of `kind` with `data`.
fn sentence(kind: &str, data: &Value, names: &Names) -> String {
    match kind {
        "created" => "Sujet proposé".to_owned(),
        "edited" => {
            let fields: Vec<&str> = data
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|field| match field {
                    "title" => "titre",
                    "description" => "description",
                    _ => "autre champ",
                })
                .collect();
            if fields.is_empty() {
                "Sujet modifié".to_owned()
            } else {
                format!("Sujet modifié ({})", fields.join(", "))
            }
        }
        "validated" => "Sujet validé et ouvert".to_owned(),
        "withdrawn" => "Sujet retiré par son auteur".to_owned(),
        "comment_hidden" => "Commentaire masqué".to_owned(),
        "contact_attached" => format!("Intervenant ajouté : {}", text(data, "name").unwrap_or("?")),
        "contact_detached" => format!("Intervenant retiré : {}", text(data, "name").unwrap_or("?")),
        "done_outside" => format!(
            "Réalisation consignée : le {}",
            french_date(text(data, "done_on").unwrap_or("?"))
        ),
        "decided_outside" => format!(
            "Décision prise hors application consignée ({}) : {}, le {}",
            if text(data, "outcome") == Some("rejected") {
                "rejetée"
            } else {
                "adoptée"
            },
            text(data, "source").unwrap_or("?"),
            french_date(text(data, "decided_on").unwrap_or("?"))
        ),
        "syndic_response_recorded" => match text(data, "received_on") {
            Some(date) => format!("Réponse du Syndic du {} enregistrée", french_date(date)),
            None => "Réponse du Syndic enregistrée".to_owned(),
        },
        "participant_added" => format!("{} rejoint les participants", names.member(data)),
        "tag_added" => format!("Étiquette « {} » ajoutée", names.tag(data)),
        "tag_removed" => format!("Étiquette « {} » retirée", names.tag(data)),
        "poll_opened" => match text(data, "last_day") {
            Some(day) => format!("Scrutin ouvert, jusqu'au {} inclus", french_date(day)),
            None => "Scrutin ouvert".to_owned(),
        },
        "poll_closed" => match text(data, "outcome") {
            Some("adopted") => "Le vote s'est terminé : proposition adoptée".to_owned(),
            Some("rejected") => "Le vote s'est terminé : proposition rejetée".to_owned(),
            Some("rejected_no_votes") => {
                "Le vote s'est terminé : proposition rejetée, aucun vote exprimé".to_owned()
            }
            _ => "Le vote s'est terminé".to_owned(),
        },
        "cs_motion_vote" if text(data, "kind") == Some("subject_abandonment") => {
            let approve = data
                .get("approve")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match (approve, text(data, "reason")) {
                (true, _) => "A approuvé l'abandon du sujet".to_owned(),
                (false, Some(reason)) => format!("S'est opposé à l'abandon : « {reason} »"),
                (false, None) => "S'est opposé à l'abandon".to_owned(),
            }
        }
        "cs_motion_opened" => match text(data, "reason") {
            Some(reason) => format!("A proposé d'abandonner le sujet : « {reason} »"),
            None => "A proposé d'abandonner le sujet".to_owned(),
        },
        "abandoned" => "Sujet abandonné par le conseil syndical".to_owned(),
        "closed" => match text(data, "note") {
            Some(note) => format!("Sujet clos : « {note} »"),
            None => "Sujet clos".to_owned(),
        },
        "reopened" => "Sujet rouvert".to_owned(),
        "attachment_deleted" => match text(data, "name") {
            Some(name) => format!("Pièce jointe « {name} » supprimée"),
            None => "Pièce jointe supprimée".to_owned(),
        },
        "handed_to_syndic" => match (text(data, "on"), text(data, "request")) {
            (Some(on), Some(request)) => format!(
                "Transmission consignée, faite hors application le {} : « {request} »",
                french_date(on)
            ),
            (None, Some(request)) => format!("Transmis au Syndic : « {request} »"),
            _ => "Transmis au Syndic".to_owned(),
        },
        "made_visible_to_syndic" => match text(data, "message") {
            Some(message) => format!("Montré au Syndic : « {message} »"),
            None => "Montré au Syndic".to_owned(),
        },
        "permalink_enabled" => "Lien de partage en lecture seule activé".to_owned(),
        "permalink_revoked" => "Lien de partage en lecture seule révoqué".to_owned(),
        "syndic_acknowledged" => syndic_step("Pris en compte par le Syndic", data),
        "syndic_done" => syndic_step("Signalé comme réalisé par le Syndic", data),
        "cs_motion_vote" => {
            let approve = data
                .get("approve")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match (approve, text(data, "reason")) {
                (true, _) => "A certifié le résultat du vote".to_owned(),
                (false, Some(reason)) => {
                    format!("A refusé de certifier le résultat : « {reason} »")
                }
                (false, None) => "A refusé de certifier le résultat".to_owned(),
            }
        }
        "certified" => "Résultat du vote certifié par le conseil syndical".to_owned(),
        "not_certified" => "Résultat du vote non certifié par le conseil syndical".to_owned(),
        "poll_question_edited" => {
            let fields: Vec<&str> = data
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|field| match field {
                    "question" => "proposition",
                    "anonymous" => "noms masqués",
                    _ => "autre réglage",
                })
                .collect();
            format!("Scrutin modifié ({})", fields.join(", "))
        }
        "poll_deadline_changed" => format!(
            "Échéance du scrutin : {} → {} inclus",
            french_date(text(data, "old").unwrap_or("?")),
            french_date(text(data, "new").unwrap_or("?"))
        ),
        _ => "Autre événement".to_owned(),
    }
}

/// The history of `subject`, oldest first.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn history_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Vec<HistoryEntry>, AppError> {
    let rows = sqlx::query!(
        r#"select e.kind, e.data, e.actor_kind::text as "actor_kind!",
                  e.actor_membership_id as "actor: MembershipId",
                  to_char(e.created_at at time zone 'Europe/Paris', 'DD/MM/YYYY') as "date!"
           from subject_events e
           where e.subject_id = $1
           order by e.created_at, e.id"#,
        subject as SubjectId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let names = names_for(conn, subject).await?;
    Ok(rows
        .into_iter()
        .map(|row| HistoryEntry {
            sentence: sentence(&row.kind, &row.data, &names),
            actor: match row.actor_kind.as_str() {
                "member" => row
                    .actor
                    .and_then(|id| names.members.get(&id.to_string()).cloned()),
                "syndic_link" => Some("le Syndic".to_owned()),
                _ => None,
            },
            date: row.date,
        })
        .collect())
}

/// The names of every member and tag the history of `subject` mentions.
async fn names_for(conn: &mut PgConnection, subject: SubjectId) -> Result<Names, AppError> {
    let members = sqlx::query!(
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name
           from memberships m join users u on u.id = m.user_id
           where m.id in (select e.actor_membership_id from subject_events e
                          where e.subject_id = $1 and e.actor_membership_id is not null
                          union
                          select (e.data->>'membership_id')::uuid from subject_events e
                          where e.subject_id = $1 and e.data ? 'membership_id')"#,
        subject as SubjectId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let tags = sqlx::query!(
        r#"select t.id as "id: TagId", t.name::text as "name!" from tags t
           where t.id in (select (e.data->>'tag_id')::uuid from subject_events e
                          where e.subject_id = $1 and e.data ? 'tag_id')"#,
        subject as SubjectId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(Names {
        members: members
            .into_iter()
            .map(|row| {
                (
                    row.id.to_string(),
                    display_name(row.first_name.as_deref(), row.last_name.as_deref()),
                )
            })
            .collect(),
        tags: tags
            .into_iter()
            .map(|row| (row.id.to_string(), row.name))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn milestones() -> Milestones {
        Milestones {
            proposed_on: "01/06/2026".to_owned(),
            opened_on: Some("02/06/2026".to_owned()),
            closed_on: Some("20/06/2026".to_owned()),
            ..Milestones::default()
        }
    }

    fn states(steps: &[Step]) -> Vec<(&str, StepState)> {
        steps.iter().map(|step| (step.label, step.state)).collect()
    }

    #[test]
    fn an_adopted_decision_has_the_handover_ahead() {
        let steps = progress(
            SubjectStatus::Decided,
            SubjectVisibility::Public,
            Some(DecisionOutcome::Adopted),
            &milestones(),
        );
        assert_eq!(steps.len(), 6);
        assert_eq!(steps[2].state, StepState::Current);
        assert_eq!(steps[2].date.as_deref(), Some("20/06/2026"));
        assert_eq!(steps[3].state, StepState::Upcoming);
        assert_eq!(steps[3].date, None);
    }

    #[test]
    fn a_decision_carried_out_without_the_syndic_skips_the_syndic_steps() {
        let steps = progress(
            SubjectStatus::Decided,
            SubjectVisibility::Public,
            Some(DecisionOutcome::Adopted),
            &Milestones {
                done_outside_on: Some("18/12/2025".to_owned()),
                ..milestones()
            },
        );
        assert_eq!(
            states(&steps),
            [
                ("En attente de validation", StepState::Done),
                ("Ouvert", StepState::Done),
                ("Décidé", StepState::Done),
                ("Réalisé", StepState::Done),
            ]
        );
        assert_eq!(steps[3].date.as_deref(), Some("18/12/2025"));
    }

    #[test]
    fn an_abandoned_subject_ends_after_the_steps_it_reached() {
        let opened = progress(
            SubjectStatus::Abandoned,
            SubjectVisibility::Public,
            None,
            &milestones(),
        );
        assert_eq!(
            states(&opened),
            [
                ("En attente de validation", StepState::Done),
                ("Ouvert", StepState::Done),
                ("Abandonné", StepState::Ending),
            ]
        );
        let refused = progress(
            SubjectStatus::Abandoned,
            SubjectVisibility::Public,
            None,
            &Milestones {
                opened_on: None,
                ..milestones()
            },
        );
        assert_eq!(refused.len(), 2);
    }

    #[test]
    fn an_unknown_event_reads_neutrally_and_dates_read_in_french() {
        let names = Names::default();
        assert_eq!(
            sentence("some_future_event", &Value::Null, &names),
            "Autre événement"
        );
        assert_eq!(french_date("2026-12-01"), "01/12/2026");
    }
}
