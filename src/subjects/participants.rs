//! The participants of a private subject (0021): the active owners and
//! co-members its author, or a CS member, lets in. CS members may be
//! chosen too, so they keep access if they leave the CS. Nobody is removed
//! in this version (deferred, see the 0021 plan).

use std::collections::HashSet;

use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::cs::assembly::{Candidate, candidates};
use crate::domain::enums::{SubjectStatus, SubjectVisibility};
use crate::domain::ids::{CommunityId, MembershipId, SubjectId};
use crate::error::AppError;
use crate::jobs::job::{Job, SubjectEmail, enqueue_job};
use crate::routing::CurrentCommunity;
use crate::subjects::history::{SubjectEvent, record_subject_event};
use crate::subjects::view::{PageExtras, Viewer, render_subject_page, visible_subject};

/// Someone who may be added, as the checkbox shows them.
#[derive(Debug, Clone)]
pub(crate) struct ParticipantChoice {
    pub(crate) membership_id: MembershipId,
    pub(crate) label: String,
}

/// The active owners and co-members who may be added, but those in
/// `excluded`: each owner followed by their co-members, CS members marked.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn choices(
    conn: &mut PgConnection,
    community: CommunityId,
    excluded: &HashSet<MembershipId>,
) -> Result<Vec<ParticipantChoice>, AppError> {
    let people = candidates(&mut *conn, community)
        .await
        .map_err(AppError::internal)?;
    let cs: HashSet<MembershipId> = sqlx::query_scalar!(
        r#"select membership_id as "id: MembershipId" from cs_mandates
           where community_id = $1 and ended_on is null"#,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .into_iter()
    .collect();
    let label = |person: &Candidate| {
        let mut label = person.name.clone();
        if person.is_co_member() {
            label.push_str(" (co-membre)");
        }
        if cs.contains(&person.membership_id) {
            label.push_str(" (conseil syndical)");
        }
        label
    };
    Ok(by_household(&people)
        .into_iter()
        .filter(|person| !excluded.contains(&person.membership_id))
        .map(|person| ParticipantChoice {
            membership_id: person.membership_id,
            label: label(person),
        })
        .collect())
}

/// Owners in their given order, each followed by their co-members; any
/// co-member whose owner is not listed comes last.
fn by_household(people: &[Candidate]) -> Vec<&Candidate> {
    let owners: HashSet<MembershipId> = people
        .iter()
        .filter(|person| !person.is_co_member())
        .map(|person| person.membership_id)
        .collect();
    let mut ordered = Vec::with_capacity(people.len());
    for owner in people.iter().filter(|person| !person.is_co_member()) {
        ordered.push(owner);
        ordered.extend(
            people
                .iter()
                .filter(|person| person.owner == Some(owner.membership_id)),
        );
    }
    ordered.extend(
        people
            .iter()
            .filter(|person| person.owner.is_some_and(|owner| !owners.contains(&owner))),
    );
    ordered
}

/// The ticked people, as membership ids, if every one of them is among
/// `choices`; the message to show otherwise.
pub(crate) fn chosen(
    ticked: &[String],
    choices: &[ParticipantChoice],
) -> Result<Vec<MembershipId>, String> {
    let allowed: HashSet<String> = choices
        .iter()
        .map(|choice| choice.membership_id.to_string())
        .collect();
    if ticked.iter().any(|id| !allowed.contains(id)) {
        return Err("Une personne cochée ne peut pas être ajoutée à ce sujet.".to_owned());
    }
    Ok(choices
        .iter()
        .filter(|choice| ticked.contains(&choice.membership_id.to_string()))
        .map(|choice| choice.membership_id)
        .collect())
}

/// Adds `people` to `subject`, each recorded in its history.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn add(
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    actor: MembershipId,
    people: &[MembershipId],
) -> Result<(), AppError> {
    for person in people {
        sqlx::query!(
            "insert into subject_participants (subject_id, membership_id, community_id, added_by)
             values ($1, $2, $3, $4)",
            subject as SubjectId,
            *person as MembershipId,
            community as CommunityId,
            actor as MembershipId
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
        record_subject_event(
            conn,
            community,
            subject,
            actor,
            SubjectEvent::ParticipantAdded,
            json!({ "membership_id": person }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(())
}

/// The participants of `subject`, by name.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn names_of(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<Vec<String>, AppError> {
    let rows = sqlx::query!(
        r#"select u.first_name, u.last_name
           from subject_participants p
           join memberships m on m.id = p.membership_id
           join users u on u.id = m.user_id
           where p.subject_id = $1
           order by u.last_name, u.first_name"#,
        subject as SubjectId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            crate::lots::list::display_name(row.first_name.as_deref(), row.last_name.as_deref())
        })
        .collect())
}

/// Who may not be added to `subject` again: its author and its participants.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn already_in(
    conn: &mut PgConnection,
    subject: SubjectId,
) -> Result<HashSet<MembershipId>, AppError> {
    Ok(sqlx::query_scalar!(
        r#"select author_membership_id as "id!: MembershipId" from subjects where id = $1
           union
           select membership_id from subject_participants where subject_id = $1"#,
        subject as SubjectId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?
    .into_iter()
    .collect())
}

/// Whether participants may still be added to a subject in this status.
pub(crate) fn open_to_new_participants(status: SubjectStatus) -> bool {
    match status {
        SubjectStatus::Pending | SubjectStatus::Open => true,
        SubjectStatus::Decided
        | SubjectStatus::HandedToSyndic
        | SubjectStatus::Acknowledged
        | SubjectStatus::Done
        | SubjectStatus::Closed
        | SubjectStatus::Abandoned
        | SubjectStatus::Withdrawn => false,
    }
}

/// `POST /subjects/{subject_id}/participants`: the author or a CS member
/// lets more people into a private subject. Once it is open, each of them
/// is told (email 05, private variant).
pub(crate) async fn add_participants(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(subject): Path<SubjectId>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let viewer = Viewer::of(&mut tx, community.id, &user)
        .await?
        .ok_or(AppError::NotFound)?;
    let shown = visible_subject(&mut tx, community.id, viewer, subject).await?;
    if shown.visibility != SubjectVisibility::Private {
        return Err(AppError::NotFound);
    }
    if shown.author_id != viewer.membership_id && !viewer.is_cs {
        return Err(AppError::Forbidden);
    }
    let status = sqlx::query_scalar!(
        r#"select status as "status: SubjectStatus" from subjects where id = $1 for update"#,
        subject as SubjectId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if !open_to_new_participants(status) {
        return Err(AppError::Forbidden);
    }
    let excluded = already_in(&mut tx, subject).await?;
    let offered = choices(&mut tx, community.id, &excluded).await?;
    let ticked: Vec<String> = pairs
        .into_iter()
        .filter(|(name, _)| name == "participant")
        .map(|(_, value)| value)
        .collect();
    let people = match chosen(&ticked, &offered) {
        Ok(people) if !people.is_empty() => people,
        Ok(_) => {
            return refused(
                &state,
                community,
                user,
                subject,
                "Cochez au moins une personne.",
            )
            .await;
        }
        Err(error) => return refused(&state, community, user, subject, &error).await,
    };
    add(
        &mut tx,
        community.id,
        subject,
        viewer.membership_id,
        &people,
    )
    .await?;
    if status == SubjectStatus::Open {
        for recipient in &people {
            let job = Job::SubjectOpenedEmail(SubjectEmail {
                community_id: community.id,
                subject_id: subject,
                recipient: *recipient,
            });
            let dedup = format!("subject_opened:{subject}:{recipient}");
            enqueue_job(&mut *tx, &job, Some(&dedup))
                .await
                .map_err(AppError::internal)?;
        }
    }
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!(added = people.len(), "subject participants added");
    Ok(Redirect::to(&format!("/subjects/{subject}#participants")).into_response())
}

async fn refused(
    state: &AppState,
    community: CurrentCommunity,
    user: CurrentUser,
    subject: SubjectId,
    error: &str,
) -> Result<Response, AppError> {
    let extras = PageExtras {
        participant_error: Some(error.to_owned()),
        ..PageExtras::default()
    };
    render_subject_page(state, community, user, subject, extras).await
}

/// The participants of a private subject page: their names, and who the
/// viewer may still add.
#[derive(Default)]
pub(crate) struct ParticipantSection {
    pub(crate) names: Vec<String>,
    pub(crate) choices: Vec<ParticipantChoice>,
}

/// The participant section of `subject`, empty for a public one.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn participant_section(
    conn: &mut PgConnection,
    community: CommunityId,
    viewer: Viewer,
    subject: &crate::subjects::view::ShownSubject,
) -> Result<ParticipantSection, AppError> {
    if !subject.is_private() {
        return Ok(ParticipantSection::default());
    }
    let may_add = (subject.author_id == viewer.membership_id || viewer.is_cs)
        && open_to_new_participants(subject.status);
    let choices = if may_add {
        let excluded = already_in(&mut *conn, subject.id).await?;
        choices(&mut *conn, community, &excluded).await?
    } else {
        Vec::new()
    };
    Ok(ParticipantSection {
        names: names_of(&mut *conn, subject.id).await?,
        choices,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> MembershipId {
        uuid::Uuid::from_u128(n).to_string().parse().unwrap()
    }

    fn person(n: u128, owner: Option<u128>) -> Candidate {
        Candidate {
            membership_id: id(n),
            name: format!("Personne {n}"),
            owner: owner.map(id),
        }
    }

    #[test]
    fn co_members_follow_their_owner() {
        let people = [
            person(1, None),
            person(2, None),
            person(3, Some(1)),
            person(4, Some(9)),
        ];
        let order: Vec<MembershipId> = by_household(&people)
            .iter()
            .map(|person| person.membership_id)
            .collect();
        assert_eq!(order, [id(1), id(3), id(2), id(4)]);
    }

    #[test]
    fn only_offered_people_can_be_chosen() {
        let offered = [ParticipantChoice {
            membership_id: id(1),
            label: "Alice".to_owned(),
        }];
        assert_eq!(chosen(&[id(1).to_string()], &offered), Ok(vec![id(1)]));
        assert!(chosen(&[id(2).to_string()], &offered).is_err());
    }
}
