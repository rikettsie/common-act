//! `/lots/{lot_id}/owner`: recording the sale of a lot, or giving a first
//! owner to a lot that has none. The current ownership period is closed at
//! the sale and a new one opens, so past weights stay reproducible.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use crate::admin::{PersonName, find_or_create_user};
use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::{CommunityId, LotId, LotOwnershipId, MembershipId};
use crate::domain::phone::phone_numbers;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::layout::{Layout, Section};
use crate::lots::fields;
use crate::lots::import::owner_membership;
use crate::lots::list::display_name;

/// The form, as typed. `owner` is an existing owner's membership, or empty
/// for a new person described by the other fields.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct OwnerForm {
    date: String,
    owner: String,
    last_name: String,
    first_name: String,
    email: String,
    /// A new person's phone numbers, one per line (0041).
    #[serde(default)]
    phone_numbers: String,
}

/// An owner offered in the list.
struct OwnerChoice {
    id: MembershipId,
    label: String,
}

#[derive(Template)]
#[template(path = "lots/owner.html")]
struct OwnerPage {
    layout: Layout,
    lot_id: LotId,
    lot_number: String,
    current_owner: Option<String>,
    owners: Vec<OwnerChoice>,
    form: OwnerForm,
    errors: Vec<String>,
}

/// The lot and its open ownership period, if any.
struct LotState {
    number: String,
    current: Option<CurrentOwnership>,
}

struct CurrentOwnership {
    id: LotOwnershipId,
    owner: MembershipId,
    owner_name: String,
    since: OffsetDateTime,
    /// `since`, as a date in Paris.
    since_day: Date,
}

/// The new owner, once the form is understood.
enum NewOwner {
    Existing(MembershipId),
    Person {
        email: lettre::Address,
        name: PersonName,
        phone_numbers: Option<Vec<String>>,
    },
}

/// `GET /lots/{lot_id}/owner`.
pub(crate) async fn owner_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(lot_id): Path<LotId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let lot = lot_state(&mut conn, cs.community.id, lot_id).await?;
    page(&mut conn, cs, lot_id, lot, OwnerForm::default(), Vec::new()).await
}

/// `POST /lots/{lot_id}/owner`.
pub(crate) async fn change_owner(
    State(state): State<AppState>,
    cs: CsMember,
    Path(lot_id): Path<LotId>,
    Form(form): Form<OwnerForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let lot = lot_state(&mut tx, cs.community.id, lot_id).await?;
    let date = Date::parse(
        form.date.trim(),
        format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| "Date de la mutation invalide.".to_owned());
    let new_owner = read_new_owner(&form);
    let (date, new_owner) = match (date, new_owner) {
        (Ok(date), Ok(new_owner)) => (date, new_owner),
        (date, new_owner) => {
            let errors = [date.err(), new_owner.err().map(|errors| errors.join(" "))]
                .into_iter()
                .flatten()
                .collect();
            return page(&mut tx, cs, lot_id, lot, form, errors).await;
        }
    };

    let start = sale_start(&mut tx, date).await?;
    if let Err(error) = check_start(&mut tx, lot_id, &lot, &start).await? {
        return page(&mut tx, cs, lot_id, lot, form, vec![error]).await;
    }
    let new_owner = match resolve_owner(&mut tx, cs.community.id, new_owner).await? {
        Ok(owner) => owner,
        Err(error) => return page(&mut tx, cs, lot_id, lot, form, vec![error]).await,
    };
    if lot.current.as_ref().map(|current| current.owner) == Some(new_owner) {
        let error = "Cette personne est déjà propriétaire du lot.".to_owned();
        return page(&mut tx, cs, lot_id, lot, form, vec![error]).await;
    }

    if let Some(current) = &lot.current {
        sqlx::query!(
            "update lot_ownerships set valid_during = tstzrange(lower(valid_during), $2)
             where id = $1",
            current.id as LotOwnershipId,
            start.instant
        )
        .execute(&mut *tx)
        .await
        .map_err(AppError::internal)?;
    }
    sqlx::query!(
        "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
         values ($1, $2, $3, tstzrange($4, null))",
        cs.community.id as CommunityId,
        lot_id as LotId,
        new_owner as MembershipId,
        start.instant
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    record_member_event(
        &mut tx,
        cs.community.id,
        cs.user.user_id,
        CommunityEvent::OwnershipChanged,
        json!({
            "lot_id": lot_id,
            "number": lot.number,
            "from_membership_id": lot.current.as_ref().map(|current| current.owner),
            "to_membership_id": new_owner,
            "date": date.to_string(),
        }),
    )
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    Ok(Redirect::to("/lots").into_response())
}

fn read_new_owner(form: &OwnerForm) -> Result<NewOwner, Vec<String>> {
    if !form.owner.trim().is_empty() {
        return form
            .owner
            .trim()
            .parse()
            .map(NewOwner::Existing)
            .map_err(|_| vec!["Propriétaire inconnu.".to_owned()]);
    }
    let email = fields::email(&form.email);
    let last_name = fields::person_name(&form.last_name, "Nom");
    let first_name = fields::person_name(&form.first_name, "Prénom");
    let phones = phone_numbers(&form.phone_numbers);
    match (email, last_name, first_name, phones) {
        (Ok(email), Ok(last_name), Ok(first_name), Ok(phone_numbers)) => Ok(NewOwner::Person {
            email,
            name: PersonName {
                first_name,
                last_name,
            },
            phone_numbers,
        }),
        (email, last_name, first_name, phones) => {
            Err([email.err(), last_name.err(), first_name.err()]
                .into_iter()
                .flatten()
                .chain(phones.err().into_iter().flatten())
                .collect())
        }
    }
}

/// When a sale dated `date` takes effect, and whether that date is ahead.
struct SaleStart {
    instant: OffsetDateTime,
    in_future: bool,
}

/// Midnight in Paris on `date`; a sale dated today takes effect now
/// instead, so that a lot imported earlier today can still be handed over.
async fn sale_start(conn: &mut PgConnection, date: Date) -> Result<SaleStart, AppError> {
    let row = sqlx::query!(
        r#"select case when $1::date = (now() at time zone 'Europe/Paris')::date then now()
                       else ($1::date::timestamp at time zone 'Europe/Paris') end as "instant!",
                  $1::date > (now() at time zone 'Europe/Paris')::date as "in_future!""#,
        date
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(SaleStart {
        instant: row.instant,
        in_future: row.in_future,
    })
}

/// The sale must not be ahead, and must come after the current period's
/// start and after any earlier period.
async fn check_start(
    conn: &mut PgConnection,
    lot_id: LotId,
    lot: &LotState,
    start: &SaleStart,
) -> Result<Result<(), String>, AppError> {
    if start.in_future {
        return Ok(Err(
            "La date de la vente ne peut pas être dans le futur.".to_owned()
        ));
    }
    if let Some(current) = &lot.current
        && start.instant <= current.since
    {
        return Ok(Err(format!(
            "La propriété en cours a commencé le {} : la vente doit être datée après.",
            french_date(current.since_day)
        )));
    }
    let overlaps = sqlx::query_scalar!(
        r#"select exists (
               select 1 from lot_ownerships
               where lot_id = $1 and upper(valid_during) is not null
                 and valid_during && tstzrange($2, null)
           ) as "exists!""#,
        lot_id as LotId,
        start.instant
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(if overlaps {
        Err("Une propriété antérieure du lot couvre déjà cette date.".to_owned())
    } else {
        Ok(())
    })
}

/// The membership of the new owner: an existing owner of this community,
/// or the person typed in (account and `listed` membership created if
/// needed). A member with another role cannot become an owner.
async fn resolve_owner(
    conn: &mut PgConnection,
    community: CommunityId,
    new_owner: NewOwner,
) -> Result<Result<MembershipId, String>, AppError> {
    match new_owner {
        NewOwner::Existing(membership) => {
            let is_owner = sqlx::query_scalar!(
                r#"select exists (
                       select 1 from memberships
                       where id = $1 and community_id = $2 and role = 'owner'
                         and status in ('listed', 'invited', 'active')
                   ) as "exists!""#,
                membership as MembershipId,
                community as CommunityId
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(AppError::internal)?;
            Ok(if is_owner {
                Ok(membership)
            } else {
                Err("Propriétaire inconnu.".to_owned())
            })
        }
        NewOwner::Person {
            email,
            name,
            phone_numbers,
        } => {
            let other_role = sqlx::query_scalar!(
                r#"select m.role as "role: MembershipRole" from memberships m
                   join users u on u.id = m.user_id
                   where m.community_id = $1 and u.email = $2::text::citext and m.role <> 'owner'"#,
                community as CommunityId,
                email.to_string()
            )
            .fetch_optional(&mut *conn)
            .await
            .map_err(AppError::internal)?;
            if other_role.is_some() {
                return Ok(Err(format!(
                    "{email} est déjà membre de la copropriété comme co-membre ou contact du Syndic."
                )));
            }
            let user = find_or_create_user(conn, &email, Some(&name))
                .await
                .map_err(AppError::internal)?;
            let membership = owner_membership(conn, community, user).await?;
            // An owner already listed keeps the numbers they have.
            sqlx::query!(
                "update memberships set contact_phone_numbers = $2
                 where id = $1 and contact_phone_numbers is null",
                membership as MembershipId,
                phone_numbers.as_deref()
            )
            .execute(&mut *conn)
            .await
            .map_err(AppError::internal)?;
            Ok(Ok(membership))
        }
    }
}

fn french_date(date: Date) -> String {
    format!(
        "{:02}/{:02}/{}",
        date.day(),
        u8::from(date.month()),
        date.year()
    )
}

async fn lot_state(
    conn: &mut PgConnection,
    community: CommunityId,
    lot_id: LotId,
) -> Result<LotState, AppError> {
    let number = sqlx::query_scalar!(
        "select number from lots where id = $1 and community_id = $2 for update",
        lot_id as LotId,
        community as CommunityId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    let current = sqlx::query!(
        r#"select o.id as "id: LotOwnershipId", o.owner_membership_id as "owner: MembershipId",
                  lower(o.valid_during) as "since!",
                  (lower(o.valid_during) at time zone 'Europe/Paris')::date as "since_day!",
                  u.first_name, u.last_name
           from lot_ownerships o
           join memberships m on m.id = o.owner_membership_id
           join users u on u.id = m.user_id
           where o.lot_id = $1 and upper(o.valid_during) is null"#,
        lot_id as LotId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .map(|row| CurrentOwnership {
        id: row.id,
        owner: row.owner,
        owner_name: display_name(row.first_name.as_deref(), row.last_name.as_deref()),
        since: row.since,
        since_day: row.since_day,
    });
    Ok(LotState { number, current })
}

async fn page(
    conn: &mut PgConnection,
    cs: CsMember,
    lot_id: LotId,
    lot: LotState,
    form: OwnerForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let owners = sqlx::query!(
        r#"select m.id as "id: MembershipId", u.first_name, u.last_name, u.email::text as email
           from memberships m
           join users u on u.id = m.user_id
           where m.community_id = $1 and m.role = 'owner'
             and m.status in ('listed', 'invited', 'active')
           order by u.last_name, u.first_name"#,
        cs.community.id as CommunityId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?
    .into_iter()
    .map(|row| OwnerChoice {
        id: row.id,
        label: format!(
            "{} ({})",
            display_name(row.first_name.as_deref(), row.last_name.as_deref()),
            row.email.unwrap_or_default()
        ),
    })
    .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = OwnerPage {
        layout: Layout::cs(&cs, Section::Lots),
        lot_id,
        lot_number: lot.number,
        current_owner: lot.current.map(|current| {
            format!(
                "{}, depuis le {}",
                current.owner_name,
                french_date(current.since_day)
            )
        }),
        owners,
        form,
        errors,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}
