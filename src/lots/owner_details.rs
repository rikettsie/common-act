//! Correcting an owner's name or address (0052), by any CS member. A new
//! address moves the owner to that address's account, created if needed;
//! the links and sessions of the former address stop working, and a
//! signed-up owner's former address is told (email 18).

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use lettre::Address;
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgConnection, PgPool};

use crate::admin::{PersonName, find_or_create_user};
use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::auth::session::revoke_member_access;
use crate::domain::enums::MembershipStatus;
use crate::domain::ids::{CommunityId, MembershipId, UserId};
use crate::domain::subdomain::Subdomain;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::jobs::JobError;
use crate::jobs::job::{AddressReplacedEmail, Job, enqueue_job};
use crate::layout::{Layout, Section};
use crate::links::Links;
use crate::lots::fields;
use crate::lots::list::display_name;
use crate::mail::Mailer;
use crate::mail::templates::{AddressReplaced, address_replaced_email};

/// The form, as sent.
#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct DetailsForm {
    #[serde(default)]
    first_name: String,
    #[serde(default)]
    last_name: String,
    #[serde(default)]
    email: String,
}

#[derive(Template)]
#[template(path = "lots/owner_edit.html")]
struct EditPage {
    layout: Layout,
    owner: MembershipId,
    owner_name: String,
    form: DetailsForm,
    errors: Vec<String>,
    /// A signed-up owner: their former address will be told of a change.
    signed_up: bool,
}

/// An owner of the community, as stored.
struct StoredOwner {
    user: UserId,
    status: MembershipStatus,
    email: String,
    first_name: String,
    last_name: String,
}

/// The owner `owner` of `community`, still listed, invited, signed up or
/// having declined; anyone else is not found.
async fn stored_owner(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
) -> Result<StoredOwner, AppError> {
    sqlx::query!(
        r#"select m.user_id as "user: UserId", m.status as "status: MembershipStatus",
                  u.email::text as "email?", u.first_name, u.last_name
           from memberships m join users u on u.id = m.user_id
           where m.id = $1 and m.community_id = $2 and m.role = 'owner'
             and m.status in ('listed', 'invited', 'active', 'declined')"#,
        owner as MembershipId,
        community as CommunityId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .and_then(|row| {
        Some(StoredOwner {
            user: row.user,
            status: row.status,
            email: row.email?,
            first_name: row.first_name.unwrap_or_default(),
            last_name: row.last_name.unwrap_or_default(),
        })
    })
    .ok_or(AppError::NotFound)
}

fn edit_page(
    cs: &CsMember,
    owner: MembershipId,
    stored: &StoredOwner,
    form: DetailsForm,
    errors: Vec<String>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    let page = EditPage {
        layout: Layout::cs(cs, Section::Lots),
        owner,
        owner_name: display_name(Some(&stored.first_name), Some(&stored.last_name)),
        form,
        errors,
        signed_up: stored.status == MembershipStatus::Active,
    };
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

/// `GET /owners/{membership_id}/edit`: the owner's current details.
pub(crate) async fn edit_form(
    State(state): State<AppState>,
    cs: CsMember,
    Path(owner): Path<MembershipId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let stored = stored_owner(&mut conn, cs.community.id, owner).await?;
    let form = DetailsForm {
        first_name: stored.first_name.clone(),
        last_name: stored.last_name.clone(),
        email: stored.email.clone(),
    };
    edit_page(&cs, owner, &stored, form, Vec::new())
}

/// The form once checked.
struct CheckedDetails {
    name: PersonName,
    email: Address,
}

fn check(form: &DetailsForm) -> Result<CheckedDetails, Vec<String>> {
    let first_name = fields::person_name(&form.first_name, "Prénom");
    let last_name = fields::person_name(&form.last_name, "Nom");
    let email = fields::email(&form.email);
    match (first_name, last_name, email) {
        (Ok(first_name), Ok(last_name), Ok(email)) => Ok(CheckedDetails {
            name: PersonName {
                first_name,
                last_name,
            },
            email,
        }),
        (first_name, last_name, email) => Err([first_name.err(), last_name.err(), email.err()]
            .into_iter()
            .flatten()
            .collect()),
    }
}

/// `POST /owners/{membership_id}/edit`: a CS member corrects an owner.
pub(crate) async fn save(
    State(state): State<AppState>,
    cs: CsMember,
    Path(owner): Path<MembershipId>,
    Form(form): Form<DetailsForm>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let stored = stored_owner(&mut tx, cs.community.id, owner).await?;
    let details = match check(&form) {
        Ok(details) => details,
        Err(errors) => return edit_page(&cs, owner, &stored, form, errors),
    };
    let address_changed = !stored.email.eq_ignore_ascii_case(details.email.as_ref());
    let name_changed =
        stored.first_name != details.name.first_name || stored.last_name != details.name.last_name;
    let mut changed_fields = Vec::new();
    if address_changed {
        if let Err(refusal) =
            change_address(&mut tx, cs.community.id, owner, &stored, &details).await?
        {
            return edit_page(&cs, owner, &stored, form, vec![refusal.to_owned()]);
        }
        changed_fields.push("email");
    }
    // With a new address, the name is that of the new address's account.
    if name_changed && !address_changed {
        if account_is_shared(&mut tx, stored.user, owner).await? {
            return edit_page(
                &cs,
                owner,
                &stored,
                form,
                vec![
                    "Cette personne est aussi inscrite dans une autre copropriété : son nom ne peut pas être modifié ici."
                        .to_owned(),
                ],
            );
        }
        rename(&mut tx, stored.user, &details.name).await?;
        changed_fields.push("name");
    }
    if !changed_fields.is_empty() {
        record_member_event(
            &mut tx,
            cs.community.id,
            cs.user.user_id,
            CommunityEvent::OwnerDetailsChanged,
            json!({ "membership_id": owner, "fields": changed_fields }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    tx.commit().await.map_err(AppError::internal)?;
    if !changed_fields.is_empty() {
        tracing::info!("owner details corrected");
    }
    Ok(Redirect::to("/lots#owners").into_response())
}

/// Moves the owner to the account of the new address. Refused when the
/// address is already another member's in this community.
async fn change_address(
    conn: &mut PgConnection,
    community: CommunityId,
    owner: MembershipId,
    stored: &StoredOwner,
    details: &CheckedDetails,
) -> Result<Result<(), &'static str>, AppError> {
    let taken = sqlx::query_scalar!(
        r#"select exists (
               select 1 from memberships m join users u on u.id = m.user_id
               where m.community_id = $1 and u.email = $2::text::citext
           ) as "taken!""#,
        community as CommunityId,
        details.email.to_string()
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if taken {
        return Ok(Err(
            "Cette adresse est déjà celle d'un membre de la copropriété.",
        ));
    }
    let new_user = find_or_create_user(conn, &details.email, Some(&details.name))
        .await
        .map_err(AppError::internal)?;
    // Links sent to the former address are bound to the membership, not to
    // the account: they are revoked, as are its login links here.
    sqlx::query!(
        "update tokens set revoked_at = now()
         where community_id = $1 and used_at is null and revoked_at is null
           and (membership_id = $2 or (purpose = 'login' and user_id = $3))",
        community as CommunityId,
        owner as MembershipId,
        stored.user as UserId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    // An invitation or a refusal concerned the former address: the owner is
    // to be invited again, at the right one.
    sqlx::query!(
        "update memberships
         set user_id = $2,
             status = case when status in ('invited', 'declined') then 'listed' else status end,
             invited_at = case when status in ('invited', 'declined') then null else invited_at end,
             invitation_reminded_at =
                 case when status in ('invited', 'declined') then null else invitation_reminded_at end,
             do_not_contact = false
         where id = $1",
        owner as MembershipId,
        new_user as UserId
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    revoke_member_access(conn, stored.user, community).await?;
    if stored.status == MembershipStatus::Active {
        let job = Job::AddressReplacedEmail(AddressReplacedEmail {
            community_id: community,
            membership_id: owner,
            former_user: stored.user,
        });
        enqueue_job(&mut *conn, &job, None)
            .await
            .map_err(AppError::internal)?;
    }
    Ok(Ok(()))
}

/// Whether `user` has memberships other than `owner`, or administers the
/// platform: their name is then not this community's to change.
async fn account_is_shared(
    conn: &mut PgConnection,
    user: UserId,
    owner: MembershipId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from memberships where user_id = $1 and id <> $2)
               or exists (select 1 from platform_admins where user_id = $1) as "shared!""#,
        user as UserId,
        owner as MembershipId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

async fn rename(conn: &mut PgConnection, user: UserId, name: &PersonName) -> Result<(), AppError> {
    sqlx::query!(
        "update users set first_name = $2, last_name = $3 where id = $1",
        user as UserId,
        name.first_name,
        name.last_name
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

fn retryable(error: impl std::fmt::Display) -> JobError {
    JobError::Retryable(format!("address replaced email: {error}"))
}

/// Runs the `email.address_replaced` job: email 18 to the former address,
/// replies going to the current CS members.
///
/// # Errors
///
/// Returns a [`JobError`] if the database, the template or the mailer
/// fails, or a permanent one if the owner or the former account is gone.
pub async fn send_address_replaced<M: Mailer>(
    db: &PgPool,
    mailer: &M,
    links: &Links,
    job: AddressReplacedEmail,
) -> Result<(), JobError> {
    let row = sqlx::query!(
        r#"select c.name as community_name, c.subdomain,
                  former.email::text as "email?",
                  owner_user.first_name, owner_user.last_name,
                  array(select u.email::text from cs_mandates cm
                        join memberships mm on mm.id = cm.membership_id and mm.status = 'active'
                        join users u on u.id = mm.user_id
                        where cm.community_id = c.id and cm.ended_on is null and u.email is not null
                        order by u.email) as "cs_emails!: Vec<String>"
           from memberships m
           join communities c on c.id = m.community_id
           join users owner_user on owner_user.id = m.user_id
           join users former on former.id = $3
           where m.id = $2 and m.community_id = $1"#,
        job.community_id as CommunityId,
        job.membership_id as MembershipId,
        job.former_user as UserId
    )
    .fetch_optional(db)
    .await
    .map_err(retryable)?
    .ok_or_else(|| JobError::Permanent("address replaced email: no such owner".to_owned()))?;
    let Some(email) = row.email else {
        tracing::info!("address replaced email not sent: former account erased");
        return Ok(());
    };
    let subdomain = Subdomain::from_host_label(&row.subdomain).map_err(retryable)?;
    let privacy_url = links.community_url(&subdomain, "/privacy");
    let notice = AddressReplaced {
        first_name: row.first_name.as_deref().unwrap_or_default(),
        last_name: row.last_name.as_deref().unwrap_or_default(),
        community_name: &row.community_name,
    };
    let reply_to = row
        .cs_emails
        .iter()
        .filter_map(|address| address.parse().ok())
        .collect();
    let to = email
        .parse()
        .map_err(|_| JobError::Permanent("address replaced email: invalid address".to_owned()))?;
    let message = address_replaced_email(to, reply_to, &privacy_url, &notice).map_err(retryable)?;
    mailer.send(&message).await?;
    Ok(())
}
