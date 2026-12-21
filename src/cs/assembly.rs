//! Recording what a general assembly designated: the current mandates end
//! on the AG's date, and a mandate starts on that date for each person
//! designated (a re-elected member gets a new mandate). The CS is never
//! left empty, and an owner and their co-member never sit together (art. 21).

use std::collections::HashSet;

use axum::Form;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::json;
use sqlx::PgConnection;
use time::Date;
use time::macros::format_description;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::lots::list::display_name;

use super::page::render_cs_page;

/// A person who can be designated: an active owner or co-member.
pub(crate) struct Candidate {
    pub(crate) membership_id: MembershipId,
    pub(crate) name: String,
    /// For a co-member, their owner's membership.
    pub(crate) owner: Option<MembershipId>,
}

impl Candidate {
    pub(crate) fn is_co_member(&self) -> bool {
        self.owner.is_some()
    }
}

/// The active owners and co-members of `community`, by name.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn candidates(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<Vec<Candidate>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"select m.id as "id: MembershipId", m.owner_membership_id as "owner: MembershipId",
                  u.first_name, u.last_name
           from memberships m
           join users u on u.id = m.user_id
           where m.community_id = $1 and m.status = 'active'
             and m.role in ('owner', 'co_member')
           order by u.last_name, u.first_name"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| Candidate {
            membership_id: row.id,
            name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            owner: row.owner,
        })
        .collect())
}

/// The AG form as sent: `ag_date`, one `member` per ticked person, and
/// `written_mandate` when its box is ticked.
#[derive(Debug, Default, Clone)]
pub(crate) struct AssemblyForm {
    pub(crate) ag_date: String,
    pub(crate) members: Vec<String>,
    pub(crate) written_mandate: bool,
}

impl AssemblyForm {
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut form = Self::default();
        for (name, value) in pairs {
            match name.as_str() {
                "ag_date" => form.ag_date = value,
                "member" => form.members.push(value),
                "written_mandate" => form.written_mandate = true,
                _ => {}
            }
        }
        form
    }

    /// Whether `membership` is ticked.
    pub(crate) fn has(&self, membership: &MembershipId) -> bool {
        let id = membership.to_string();
        self.members.contains(&id)
    }
}

/// `POST /cs/assembly`.
pub(crate) async fn record_assembly(
    State(state): State<AppState>,
    cs: CsMember,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let form = AssemblyForm::from_pairs(pairs);
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // Two CS members recording at once: the second waits, then sees the first.
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let people = candidates(&mut tx, cs.community.id)
        .await
        .map_err(AppError::internal)?;
    let checked = match check(&mut tx, cs.community.id, &form, &people).await? {
        Ok(checked) => checked,
        Err(errors) => {
            drop(tx);
            return render_cs_page(&state, cs, Some(form), errors).await;
        }
    };
    apply(&mut tx, cs.community.id, cs.user.user_id, &checked).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!(
        members = checked.designated.len(),
        "general assembly recorded"
    );
    Ok(Redirect::to("/cs").into_response())
}

/// An AG ready to record.
struct CheckedAssembly {
    ag_date: Date,
    designated: Vec<MembershipId>,
}

async fn check(
    conn: &mut PgConnection,
    community: CommunityId,
    form: &AssemblyForm,
    people: &[Candidate],
) -> Result<Result<CheckedAssembly, Vec<String>>, AppError> {
    let mut errors = Vec::new();
    let ag_date = Date::parse(
        form.ag_date.trim(),
        format_description!("[year]-[month]-[day]"),
    )
    .ok();
    match ag_date {
        None => errors.push("Date de l'AG invalide.".to_owned()),
        Some(date) => {
            if let Some(error) = check_date(conn, community, date).await? {
                errors.push(error);
            }
        }
    }

    let known: HashSet<String> = people
        .iter()
        .map(|person| person.membership_id.to_string())
        .collect();
    if form.members.iter().any(|member| !known.contains(member)) {
        errors
            .push("Une personne cochée n'est pas un propriétaire ou co-membre inscrit.".to_owned());
    }
    let designated: Vec<&Candidate> = people
        .iter()
        .filter(|person| form.has(&person.membership_id))
        .collect();
    if designated.is_empty() {
        errors.push(
            "Cochez au moins une personne : le conseil syndical ne peut pas être vide.".to_owned(),
        );
    }
    if designated.iter().any(|person| person.is_co_member()) && !form.written_mandate {
        errors.push("Un co-membre est désigné : confirmez avoir vérifié le mandat écrit exprès du propriétaire.".to_owned());
    }
    for co_member in designated.iter().filter(|person| person.is_co_member()) {
        if let Some(owner) = designated
            .iter()
            .find(|person| Some(person.membership_id) == co_member.owner)
        {
            errors.push(format!(
                "{} et {} sont du même foyer : un propriétaire et son co-membre ne peuvent pas siéger ensemble.",
                owner.name, co_member.name
            ));
        }
    }

    Ok(match ag_date {
        Some(ag_date) if errors.is_empty() => Ok(CheckedAssembly {
            ag_date,
            designated: designated
                .iter()
                .map(|person| person.membership_id)
                .collect(),
        }),
        _ => Err(errors),
    })
}

/// Not in the future, and not before the AG of the current mandates.
async fn check_date(
    conn: &mut PgConnection,
    community: CommunityId,
    date: Date,
) -> Result<Option<String>, AppError> {
    let row = sqlx::query!(
        r#"select $2::date > (now() at time zone 'Europe/Paris')::date as "in_future!",
                  (select max(ag_date) from cs_mandates
                   where community_id = $1 and ended_on is null) as latest,
                  (select to_char(max(ag_date), 'DD/MM/YYYY') from cs_mandates
                   where community_id = $1 and ended_on is null) as latest_label"#,
        community as CommunityId,
        date
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(if row.in_future {
        Some("La date de l'AG ne peut pas être dans le futur.".to_owned())
    } else if row.latest.is_some_and(|latest| date < latest) {
        Some(format!(
            "Les mandats en cours viennent de l'AG du {} : la nouvelle AG ne peut pas être antérieure.",
            row.latest_label.unwrap_or_default()
        ))
    } else {
        None
    })
}

async fn apply(
    conn: &mut PgConnection,
    community: CommunityId,
    actor: UserId,
    assembly: &CheckedAssembly,
) -> Result<(), AppError> {
    // Recording the AG the current mandates come from again completes it
    // (someone was added later): whoever it designated and is still ticked
    // keeps their mandate, rather than getting a zero-length one in history.
    let ended = sqlx::query_scalar!(
        r#"update cs_mandates set ended_on = $2
           where community_id = $1 and ended_on is null
             and not (ag_date = $2 and membership_id = any($3))
           returning membership_id as "membership_id: MembershipId""#,
        community as CommunityId,
        assembly.ag_date,
        &assembly.designated as &[MembershipId]
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for membership in ended {
        record_member_event(
            conn,
            community,
            actor,
            CommunityEvent::CsMandateEnded,
            json!({ "membership_id": membership, "ended_on": assembly.ag_date.to_string() }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    let still_in_office = sqlx::query_scalar!(
        r#"select membership_id as "membership_id: MembershipId" from cs_mandates
           where community_id = $1 and ended_on is null"#,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    for membership in assembly
        .designated
        .iter()
        .filter(|membership| !still_in_office.contains(membership))
    {
        sqlx::query!(
            "insert into cs_mandates (community_id, membership_id, ag_date, created_by)
             values ($1, $2, $3, $4)",
            community as CommunityId,
            *membership as MembershipId,
            assembly.ag_date,
            actor as UserId
        )
        .execute(&mut *conn)
        .await
        .map_err(AppError::internal)?;
        record_member_event(
            conn,
            community,
            actor,
            CommunityEvent::CsMandateStarted,
            json!({ "membership_id": membership, "ag_date": assembly.ag_date.to_string() }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_member_fields_are_all_kept() {
        let form = AssemblyForm::from_pairs(vec![
            ("ag_date".to_owned(), "2026-06-12".to_owned()),
            ("member".to_owned(), "a".to_owned()),
            ("member".to_owned(), "b".to_owned()),
            ("written_mandate".to_owned(), "yes".to_owned()),
        ]);
        assert_eq!(form.members, ["a", "b"]);
        assert!(form.written_mandate);
        assert_eq!(form.ag_date, "2026-06-12");
    }
}
