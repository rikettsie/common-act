//! Adding a lot and correcting a lot's tantièmes, by a CS member. A
//! correction is recorded in the history and emailed (email 16) to the
//! other CS members and to the lot's owner if they have joined.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::ids::{CommunityId, LotId, MembershipId, UserId};
use crate::error::AppError;
use crate::history::{CommunityEvent, CommunityEventId, record_member_event};
use crate::jobs::job::{Job, TantiemesAudience, TantiemesChangedEmail, enqueue_job};
use crate::layout::{Layout, Section};
use crate::lots::fields;
use crate::lots::import::{general_key, insert_lot};
use crate::lots::notify::TantiemesChangedData;

fn render(page: impl Template, status: StatusCode) -> Result<Response, AppError> {
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// The new-lot form, as typed.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct NewLotForm {
    number: String,
    description: String,
    tantiemes: String,
}

#[derive(Template)]
#[template(path = "lots/new.html")]
struct NewLotPage {
    layout: Layout,
    form: NewLotForm,
    errors: Vec<String>,
}

/// `GET /lots/new`.
pub(crate) async fn new_lot_form(cs: CsMember) -> Result<Response, AppError> {
    render(
        NewLotPage {
            layout: Layout::cs(&cs, Section::Lots),
            form: NewLotForm::default(),
            errors: Vec::new(),
        },
        StatusCode::OK,
    )
}

/// `POST /lots/new`: creates a lot without owner; one can be assigned from
/// the list afterwards.
pub(crate) async fn create_lot(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<NewLotForm>,
) -> Result<Response, AppError> {
    let number = fields::lot_number(&form.number);
    let description = fields::description(&form.description);
    let tantiemes = fields::tantiemes(&form.tantiemes);
    let (number, description, tantiemes) = match (number, description, tantiemes) {
        (Ok(number), Ok(description), Ok(tantiemes)) => (number, description, tantiemes),
        (number, description, tantiemes) => {
            let errors = [number.err(), description.err(), tantiemes.err()]
                .into_iter()
                .flatten()
                .collect();
            return new_lot_error(cs, form, errors);
        }
    };

    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    if lot_number_taken(&mut tx, cs.community.id, &number).await? {
        let error = format!("Le lot {number} existe déjà.");
        return new_lot_error(cs, form, vec![error]);
    }
    let key = general_key(&mut tx, cs.community.id).await?;
    let lot = insert_lot(
        &mut tx,
        cs.community.id,
        key,
        &number,
        description.as_deref(),
        tantiemes.get(),
    )
    .await?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::LotAdded,
        json!({
            "lot_id": lot,
            "number": number,
            "tantiemes": tantiemes.get(),
            "owner_membership_id": null,
        }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/lots").into_response())
}

fn new_lot_error(
    cs: CsMember,
    form: NewLotForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    render(
        NewLotPage {
            layout: Layout::cs(&cs, Section::Lots),
            form,
            errors,
        },
        StatusCode::UNPROCESSABLE_ENTITY,
    )
}

async fn lot_number_taken(
    conn: &mut PgConnection,
    community: CommunityId,
    number: &str,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from lots where community_id = $1 and number = $2) as "exists!""#,
        community as CommunityId,
        number
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// The tantièmes form, as typed.
#[derive(Debug, Deserialize)]
pub(crate) struct TantiemesForm {
    tantiemes: String,
}

#[derive(Template)]
#[template(path = "lots/tantiemes.html")]
struct TantiemesPage {
    layout: Layout,
    lot_id: LotId,
    lot_number: String,
    current: i32,
    value: String,
    error: Option<String>,
}

/// A lot's number and general tantièmes.
struct LotTantiemes {
    number: String,
    amount: i32,
}

/// Reads a lot of `community`; with `for update`, locks its tantièmes.
async fn lot_tantiemes(
    conn: &mut PgConnection,
    community: CommunityId,
    lot: LotId,
) -> Result<LotTantiemes, AppError> {
    sqlx::query_as!(
        LotTantiemes,
        r#"select l.number, lt.amount
           from lots l
           join lot_tantiemes lt on lt.lot_id = l.id
           join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
           where l.id = $1 and l.community_id = $2
           for update of lt"#,
        lot as LotId,
        community as CommunityId
    )
    .fetch_optional(conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)
}

/// `GET /lots/{lot_id}/tantiemes`.
pub(crate) async fn tantiemes_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(lot_id): Path<LotId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let lot = lot_tantiemes(&mut conn, cs.community.id, lot_id).await?;
    render(
        TantiemesPage {
            layout: Layout::cs(&cs, Section::Lots),
            lot_id,
            lot_number: lot.number,
            current: lot.amount,
            value: lot.amount.to_string(),
            error: None,
        },
        StatusCode::OK,
    )
}

/// `POST /lots/{lot_id}/tantiemes`: corrects the lot's general tantièmes.
pub(crate) async fn change_tantiemes(
    State(state): State<AppState>,
    cs: CsMember,
    Path(lot_id): Path<LotId>,
    Form(form): Form<TantiemesForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let lot = lot_tantiemes(&mut tx, cs.community.id, lot_id).await?;
    let new = match fields::tantiemes(&form.tantiemes) {
        Ok(tantiemes) => tantiemes.get(),
        Err(error) => {
            return render(
                TantiemesPage {
                    layout: Layout::cs(&cs, Section::Lots),
                    lot_id,
                    lot_number: lot.number,
                    current: lot.amount,
                    value: form.tantiemes,
                    error: Some(error),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            );
        }
    };
    if new == lot.amount {
        return Ok(Redirect::to("/lots").into_response());
    }

    sqlx::query!(
        "update lot_tantiemes set amount = $1
         where lot_id = $2 and key_id = (
             select id from tantieme_keys where community_id = $3 and code = 'general')",
        new,
        lot_id as LotId,
        cs.community.id as CommunityId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let total = sqlx::query_scalar!(
        r#"select coalesce(sum(lt.amount), 0)::bigint as "total!"
           from lot_tantiemes lt
           join tantieme_keys k on k.id = lt.key_id and k.code = 'general'
           where lt.community_id = $1"#,
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let data = TantiemesChangedData {
        lot_id,
        number: lot.number,
        old: lot.amount,
        new,
        total,
    };
    let event = record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::TantiemesChanged,
        serde_json::to_value(&data).map_err(AppError::internal)?,
    )
    .await
    .map_err(AppError::internal)?;
    notify_tantiemes_change(&mut tx, cs.community.id, lot_id, cs.user.user_id, event).await?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/lots").into_response())
}

/// Queues email 16 for the current CS members other than `author`, and
/// the lot's owner if they have joined (and are not the author).
async fn notify_tantiemes_change(
    conn: &mut PgConnection,
    community: CommunityId,
    lot: LotId,
    author: UserId,
    event: CommunityEventId,
) -> Result<(), AppError> {
    let owner = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from lot_ownerships o
           join memberships m on m.id = o.owner_membership_id
           where o.lot_id = $1 and o.valid_during @> now()
             and m.status = 'active' and m.user_id <> $2"#,
        lot as LotId,
        author as UserId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    let cs_members = sqlx::query_scalar!(
        r#"select m.id as "id: MembershipId"
           from cs_mandates c
           join memberships m on m.id = c.membership_id
           where c.community_id = $1 and c.ended_on is null
             and m.status = 'active' and m.user_id <> $2"#,
        community as CommunityId,
        author as UserId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;

    let recipients = owner
        .map(|owner| (owner, TantiemesAudience::Owner))
        .into_iter()
        .chain(
            cs_members
                .into_iter()
                .filter(|member| Some(*member) != owner)
                .map(|member| (member, TantiemesAudience::Cs)),
        );
    for (recipient, audience) in recipients {
        let job = Job::TantiemesChangedEmail(TantiemesChangedEmail {
            community_id: community,
            event_id: event,
            recipient,
            audience,
        });
        let dedup = format!("tantiemes_changed:{}:{recipient}", event.get());
        enqueue_job(&mut *conn, &job, Some(&dedup))
            .await
            .map_err(AppError::internal)?;
    }
    Ok(())
}
