//! Recording what a general assembly designated: the current mandates end
//! on the AG's date, and a mandate starts on that date for each person
//! designated (a re-elected member gets a new mandate). The CS is never
//! left empty, and an owner and their co-member never sit together (art. 21).

use std::collections::HashSet;

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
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

use crate::layout::{Layout, Section};

use super::page::current_mandates;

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
    /// Sent by « Confirmer » on the summary.
    confirm: bool,
    /// Sent by « Corriger » on the summary.
    edit: bool,
}

impl AssemblyForm {
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut form = Self::default();
        for (name, value) in pairs {
            match name.as_str() {
                "ag_date" => form.ag_date = value,
                "member" => form.members.push(value),
                "written_mandate" => form.written_mandate = true,
                "confirm" => form.confirm = value == "yes",
                "action" => form.edit = value == "edit",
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

#[derive(Template)]
#[template(path = "cs/assembly.html")]
struct AssemblyPage {
    layout: Layout,
    candidates: Vec<Candidate>,
    form: AssemblyForm,
    errors: Vec<String>,
}

/// What recording the AG will do, shown before anything is written.
#[derive(Template)]
#[template(path = "cs/assembly_summary.html")]
struct SummaryPage {
    layout: Layout,
    form: AssemblyForm,
    /// « 12/06/2026 ».
    ag_on: String,
    change: AssemblyChange,
}

/// What an AG changes, by person.
struct AssemblyChange {
    /// Their mandate ends and they are not designated again.
    leaving: Vec<String>,
    /// Their mandate ends and a new one starts on the AG's date.
    renewed: Vec<String>,
    /// Designated again by the AG their mandate comes from: nothing changes.
    kept: Vec<String>,
    /// Not on the CS until now.
    joining: Vec<String>,
}

/// The AG form, as typed (current members ticked on first display), and
/// why it was refused.
async fn render_form(
    state: &AppState,
    cs: &CsMember,
    form: Option<AssemblyForm>,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let candidates = candidates(&mut conn, cs.community.id)
        .await
        .map_err(AppError::internal)?;
    let form = match form {
        Some(form) => form,
        None => AssemblyForm {
            members: current_mandates(&mut conn, cs.community.id)
                .await
                .map_err(AppError::internal)?
                .iter()
                .map(|member| member.membership_id.to_string())
                .collect(),
            ..AssemblyForm::default()
        },
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = AssemblyPage {
        layout: Layout::member(&cs.community, &cs.user, true, Section::Cs),
        candidates,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /cs/assembly`.
pub(crate) async fn assembly_page(
    State(state): State<AppState>,
    cs: CsMember,
) -> Result<Response, AppError> {
    render_form(&state, &cs, None, Vec::new()).await
}

/// What `assembly` will do, by person: who leaves, who is renewed, who
/// keeps their mandate (same AG) and who joins.
async fn summary(
    conn: &mut PgConnection,
    community: CommunityId,
    assembly: &CheckedAssembly,
    people: &[Candidate],
) -> Result<AssemblyChange, AppError> {
    let current = sqlx::query!(
        r#"select membership_id as "membership_id: MembershipId", ag_date from cs_mandates
           where community_id = $1 and ended_on is null"#,
        community as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    let name = |membership: MembershipId| {
        people
            .iter()
            .find(|person| person.membership_id == membership)
            .map_or_else(
                || "(membre retiré)".to_owned(),
                |person| person.name.clone(),
            )
    };
    let kept_ids: Vec<MembershipId> = current
        .iter()
        .filter(|mandate| {
            mandate.ag_date == assembly.ag_date
                && assembly.designated.contains(&mandate.membership_id)
        })
        .map(|mandate| mandate.membership_id)
        .collect();
    let in_office: Vec<MembershipId> = current
        .iter()
        .map(|mandate| mandate.membership_id)
        .collect();
    let names = |ids: &mut dyn Iterator<Item = &MembershipId>| ids.map(|id| name(*id)).collect();
    Ok(AssemblyChange {
        leaving: names(
            &mut in_office
                .iter()
                .filter(|id| !assembly.designated.contains(id)),
        ),
        renewed: names(
            &mut in_office
                .iter()
                .filter(|id| assembly.designated.contains(id) && !kept_ids.contains(id)),
        ),
        kept: names(&mut kept_ids.iter()),
        joining: names(
            &mut assembly
                .designated
                .iter()
                .filter(|id| !in_office.contains(id)),
        ),
    })
}

/// `POST /cs/assembly`: checks the form and shows what recording it will
/// do; « Confirmer » records it, « Corriger » goes back to the form.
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
    if form.edit {
        drop(tx);
        return render_form(&state, &cs, Some(form), Vec::new()).await;
    }
    let checked = match check(&mut tx, cs.community.id, &form, &people).await? {
        Ok(checked) => checked,
        Err(errors) => {
            drop(tx);
            return render_form(&state, &cs, Some(form), errors).await;
        }
    };
    if !form.confirm {
        let change = summary(&mut tx, cs.community.id, &checked, &people).await?;
        drop(tx);
        let page = SummaryPage {
            layout: Layout::member(&cs.community, &cs.user, true, Section::Cs),
            ag_on: checked
                .ag_date
                .format(format_description!("[day]/[month]/[year]"))
                .map_err(AppError::internal)?,
            form,
            change,
        };
        return Ok(Html(page.render().map_err(AppError::internal)?).into_response());
    }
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
