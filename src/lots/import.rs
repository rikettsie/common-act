//! `/lots/import`: the one-time import of the building's lots and owners
//! from a CSV file. Sending the file shows a preview and stores nothing;
//! the preview's form sends the same text back, which is checked again
//! before anything is stored, in one transaction.

use askama::Template;
use axum::Form;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};

use crate::admin::find_or_create_user;
use crate::app::AppState;
use crate::auth::cs_member::CsMember;
use crate::domain::enums::MembershipRole;
use crate::domain::ids::{CommunityId, LotId, MembershipId, TantiemeKeyId, UserId};
use crate::domain::tantiemes::TantiemesTotal;
use crate::error::AppError;
use crate::history::{CommunityEvent, record_member_event};
use crate::layout::{Layout, Section};
use crate::lots::csv_file::{self, FileError, ParsedFile};

#[derive(Template)]
#[template(path = "lots/import.html")]
struct ImportPage {
    layout: Layout,
    already_imported: bool,
    errors: Vec<FileError>,
}

/// A lot as shown in the preview.
struct PreviewLot {
    number: String,
    description: Option<String>,
    tantiemes: i32,
    owner: Option<String>,
}

#[derive(Template)]
#[template(path = "lots/import_preview.html")]
struct PreviewPage {
    layout: Layout,
    lots: Vec<PreviewLot>,
    owner_count: usize,
    total: TantiemesTotal,
    warnings: Vec<String>,
    csv: String,
}

/// What the database says about a parsed file.
struct DatabaseCheck {
    /// Problems that prevent the import.
    errors: Vec<FileError>,
    /// Facts the CS should know before confirming.
    warnings: Vec<String>,
}

fn render(page: impl Template, status: StatusCode) -> Result<Response, AppError> {
    Ok((status, Html(page.render().map_err(AppError::internal)?)).into_response())
}

fn import_page(
    cs: CsMember,
    already_imported: bool,
    errors: Vec<FileError>,
) -> Result<Response, AppError> {
    let status = if errors.is_empty() && !already_imported {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    render(
        ImportPage {
            layout: Layout::cs(&cs, Section::Lots),
            already_imported,
            errors,
        },
        status,
    )
}

async fn has_lots<'c>(
    executor: impl PgExecutor<'c>,
    community: CommunityId,
) -> Result<bool, AppError> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from lots where community_id = $1) as "exists!""#,
        community as CommunityId
    )
    .fetch_one(executor)
    .await
    .map_err(AppError::internal)
}

/// `GET /lots/import`.
pub(crate) async fn import_form(
    State(state): State<AppState>,
    cs: CsMember,
) -> Result<Response, AppError> {
    let already_imported = has_lots(&state.db, cs.community.id).await?;
    import_page(cs, already_imported, Vec::new())
}

/// `GET /lots/import/template.csv`: the empty template.
pub(crate) async fn template_file(_cs: CsMember) -> Response {
    (
        [
            (CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                CONTENT_DISPOSITION,
                "attachment; filename=\"modele-lots.csv\"",
            ),
        ],
        csv_file::template(),
    )
        .into_response()
}

/// `POST /lots/import`: reads the sent file and shows the preview, or its
/// errors. Stores nothing.
pub(crate) async fn preview(
    State(state): State<AppState>,
    cs: CsMember,
    multipart: Multipart,
) -> Result<Response, AppError> {
    if has_lots(&state.db, cs.community.id).await? {
        return import_page(cs, true, Vec::new());
    }
    let bytes = match uploaded_file(multipart).await {
        Ok(bytes) => bytes,
        Err(error) => return import_page(cs, false, vec![error]),
    };
    let file = match csv_file::parse(&bytes) {
        Ok(file) => file,
        Err(errors) => return import_page(cs, false, errors),
    };
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let check = check_against_database(&mut conn, cs.community.id, &file).await?;
    if !check.errors.is_empty() {
        return import_page(cs, false, check.errors);
    }
    // The parse succeeded, so the bytes are UTF-8.
    let csv = String::from_utf8(bytes).map_err(AppError::internal)?;
    render(preview_page(cs, file, check.warnings, csv), StatusCode::OK)
}

fn preview_page(cs: CsMember, file: ParsedFile, warnings: Vec<String>, csv: String) -> PreviewPage {
    let lots = file
        .lots
        .iter()
        .map(|lot| PreviewLot {
            number: lot.number.clone(),
            description: lot.description.clone(),
            tantiemes: lot.tantiemes.get(),
            owner: lot.owner.map(|index| {
                let owner = &file.owners[index];
                format!(
                    "{} {} ({})",
                    owner.name.first_name, owner.name.last_name, owner.email
                )
            }),
        })
        .collect();
    PreviewPage {
        layout: Layout::cs(&cs, Section::Lots),
        lots,
        owner_count: file.owners.len(),
        total: file.total,
        warnings,
        csv,
    }
}

/// The content of the form's `file` field.
async fn uploaded_file(mut multipart: Multipart) -> Result<Vec<u8>, FileError> {
    let unreadable = || FileError {
        line: None,
        message: format!(
            "Le fichier n'a pas pu être lu. Vérifiez qu'il s'agit bien d'un fichier CSV de moins de {} Ko.",
            csv_file::MAX_FILE_BYTES / 1024
        ),
    };
    while let Some(field) = multipart.next_field().await.map_err(|_| unreadable())? {
        if field.name() == Some("file") {
            let bytes = field.bytes().await.map_err(|_| unreadable())?;
            if bytes.is_empty() {
                break;
            }
            return Ok(bytes.to_vec());
        }
    }
    Err(FileError {
        line: None,
        message: "Choisissez un fichier.".to_owned(),
    })
}

/// Owners already known: a member with another role cannot also be an
/// owner; an account keeps its name even if the file spells it otherwise.
async fn check_against_database(
    conn: &mut PgConnection,
    community: CommunityId,
    file: &ParsedFile,
) -> Result<DatabaseCheck, AppError> {
    let emails: Vec<String> = file
        .owners
        .iter()
        .map(|owner| owner.email.to_string())
        .collect();
    let known = sqlx::query!(
        r#"select u.email::text as "email!", u.first_name as "first_name!", u.last_name as "last_name!",
                  m.role as "role?: MembershipRole"
           from users u
           left join memberships m on m.user_id = u.id and m.community_id = $2
           where u.email = any($1::text[]::citext[])"#,
        &emails,
        community as CommunityId
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::internal)?;

    let mut check = DatabaseCheck {
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    for person in known {
        let Some(owner) = file
            .owners
            .iter()
            .find(|owner| owner.email.to_string().eq_ignore_ascii_case(&person.email))
        else {
            continue;
        };
        match person.role {
            Some(MembershipRole::CoMember | MembershipRole::Syndic) => check.errors.push(FileError {
                line: None,
                message: format!(
                    "{} est déjà membre de la copropriété comme co-membre ou contact du Syndic : retirez ses lots du fichier ou changez d'adresse.",
                    owner.email
                ),
            }),
            Some(MembershipRole::Owner) | None => {
                if person.first_name != owner.name.first_name
                    || person.last_name != owner.name.last_name
                {
                    check.warnings.push(format!(
                        "{} a déjà un compte au nom de {} {} : ce nom est conservé.",
                        owner.email, person.first_name, person.last_name
                    ));
                }
            }
        }
    }
    Ok(check)
}

/// The form sent by the preview page.
#[derive(Deserialize)]
pub(crate) struct ConfirmForm {
    csv: String,
}

/// `POST /lots/import/confirm`: checks the text again and stores it.
pub(crate) async fn confirm(
    State(state): State<AppState>,
    cs: CsMember,
    Form(form): Form<ConfirmForm>,
) -> Result<Response, AppError> {
    let file = match csv_file::parse(form.csv.as_bytes()) {
        Ok(file) => file,
        Err(errors) => return import_page(cs, false, errors),
    };
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    // Two CS members confirming at once: the second waits, then sees the lots.
    sqlx::query!(
        "select id from communities where id = $1 for update",
        cs.community.id as CommunityId
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    if has_lots(&mut *tx, cs.community.id).await? {
        return import_page(cs, true, Vec::new());
    }
    let check = check_against_database(&mut tx, cs.community.id, &file).await?;
    if !check.errors.is_empty() {
        return import_page(cs, false, check.errors);
    }
    store(&mut tx, cs.community.id, cs.user.user_id, &file).await?;
    tx.commit().await.map_err(AppError::internal)?;
    tracing::info!(lots = file.lots.len(), "lots imported");
    Ok(Redirect::to("/lots").into_response())
}

async fn store(
    conn: &mut PgConnection,
    community: CommunityId,
    actor: UserId,
    file: &ParsedFile,
) -> Result<(), AppError> {
    let general_key = general_key(&mut *conn, community).await?;
    let mut owners = Vec::with_capacity(file.owners.len());
    for owner in &file.owners {
        let user = find_or_create_user(conn, &owner.email, Some(&owner.name))
            .await
            .map_err(AppError::internal)?;
        let membership = owner_membership(conn, community, user).await?;
        if !owner.phone_numbers.is_empty() {
            sqlx::query!(
                "update memberships set contact_phone_numbers = $2 where id = $1",
                membership as MembershipId,
                &owner.phone_numbers
            )
            .execute(&mut *conn)
            .await
            .map_err(AppError::internal)?;
        }
        owners.push(membership);
    }
    for lot in &file.lots {
        let owner = lot.owner.map(|index| owners[index]);
        let lot_id = insert_lot(
            conn,
            community,
            general_key,
            &lot.number,
            lot.description.as_deref(),
            lot.tantiemes.get(),
        )
        .await?;
        if let Some(owner) = owner {
            sqlx::query!(
                "insert into lot_ownerships (community_id, lot_id, owner_membership_id, valid_during)
                 values ($1, $2, $3, tstzrange(now(), null))",
                community as CommunityId,
                lot_id as LotId,
                owner as MembershipId
            )
            .execute(&mut *conn)
            .await
            .map_err(AppError::internal)?;
        }
        record_member_event(
            conn,
            community,
            actor,
            CommunityEvent::LotAdded,
            json!({
                "lot_id": lot_id,
                "number": lot.number,
                "tantiemes": lot.tantiemes.get(),
                "owner_membership_id": owner,
            }),
        )
        .await
        .map_err(AppError::internal)?;
    }
    Ok(())
}

/// The community's `general` tantièmes key, created with the community.
pub(crate) async fn general_key(
    conn: &mut PgConnection,
    community: CommunityId,
) -> Result<TantiemeKeyId, AppError> {
    sqlx::query_scalar!(
        r#"select id as "id: TantiemeKeyId" from tantieme_keys
           where community_id = $1 and code = 'general'"#,
        community as CommunityId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}

/// Creates a lot and its general tantièmes.
pub(crate) async fn insert_lot(
    conn: &mut PgConnection,
    community: CommunityId,
    general_key: TantiemeKeyId,
    number: &str,
    description: Option<&str>,
    tantiemes: i32,
) -> Result<LotId, AppError> {
    let lot = sqlx::query_scalar!(
        r#"insert into lots (community_id, number, description) values ($1, $2, $3)
           returning id as "id: LotId""#,
        community as CommunityId,
        number,
        description
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    sqlx::query!(
        "insert into lot_tantiemes (lot_id, key_id, community_id, amount) values ($1, $2, $3, $4)",
        lot as LotId,
        general_key as TantiemeKeyId,
        community as CommunityId,
        tantiemes
    )
    .execute(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(lot)
}

/// The owner membership of `user` in `community`: the existing one (the
/// CS member who opened the community, typically), or a new `listed` one.
pub(crate) async fn owner_membership(
    conn: &mut PgConnection,
    community: CommunityId,
    user: UserId,
) -> Result<MembershipId, AppError> {
    let existing = sqlx::query_scalar!(
        r#"select id as "id: MembershipId" from memberships
           where community_id = $1 and user_id = $2 and role = 'owner'"#,
        community as CommunityId,
        user as UserId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?;
    if let Some(id) = existing {
        return Ok(id);
    }
    sqlx::query_scalar!(
        r#"insert into memberships (community_id, user_id, role, status, invited_at)
           values ($1, $2, 'owner', 'listed', null)
           returning id as "id: MembershipId""#,
        community as CommunityId,
        user as UserId
    )
    .fetch_one(conn)
    .await
    .map_err(AppError::internal)
}
