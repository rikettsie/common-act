//! Attachments on comments (0036). A comment form may carry up to
//! [`MAX_FILES`] files of [`MAX_FILE_BYTES`]; each is recognized by its
//! content, JPEG photos lose their metadata, and the files go to the
//! [`Storage`] under random keys. They are served only to whoever may read
//! their comment (the members' thread never to the Syndic), and deleted by
//! their uploader or the CS.

use std::collections::HashMap;

use axum::Form;
use axum::body::Body;
use axum::extract::{FromRequest, Multipart, Path, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Redirect, Response};
use ring::digest::{SHA256, digest};
use serde_json::json;
use sqlx::PgConnection;

use crate::app::AppState;
use crate::auth::session::CurrentUser;
use crate::domain::enums::{CommentThread, MembershipRole};
use crate::domain::ids::{CommentId, CommunityId, MembershipId, StoredFileId, SubjectId};
use crate::error::AppError;
use crate::links::percent_encode;
use crate::routing::CurrentCommunity;
use crate::storage::jpeg::strip_metadata;
use crate::storage::sniff::{FileKind, Refused, recognize};
use crate::storage::{Storage, StorageKey};
use crate::subjects::comments::checked_body;
use crate::subjects::syndic_access::syndic_may_see;
use crate::subjects::view::{Viewer, visible_subject};

/// Files per comment (decisions.md).
pub(crate) const MAX_FILES: usize = 10;
/// Bytes per file: 20 MB (decisions.md).
pub(crate) const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;
/// The largest comment request: its files, and room for the text.
pub(crate) const MAX_REQUEST_BYTES: usize = MAX_FILES * (MAX_FILE_BYTES + 64 * 1024) + 1024 * 1024;
/// The most other text fields kept from one form (a new private subject
/// sends one per participant ticked).
const MAX_OTHER_FIELDS: usize = 500;
/// The longest original name kept.
const MAX_NAME_CHARS: usize = 200;

/// A file sent with a comment, recognized and ready to store.
pub(crate) struct Upload {
    name: String,
    kind: FileKind,
    bytes: Vec<u8>,
}

/// A comment form, with its files if it was sent as multipart: its text,
/// its files, and why they were refused, if they were.
pub(crate) struct CommentSubmission {
    pub(crate) body: String,
    pub(crate) uploads: Vec<Upload>,
    pub(crate) refusal: Option<String>,
    /// The form's other text fields, for forms that carry files besides a
    /// comment's (a decision taken outside the application, 0053).
    pub(crate) fields: HashMap<String, String>,
    /// The same fields in order, repeated ones included (the participants
    /// of a new private subject, 0054).
    pub(crate) pairs: Vec<(String, String)>,
}

impl CommentSubmission {
    /// The comment's text, checked; it may be empty only with files. Or
    /// why the submission is refused, files included, in French.
    pub(crate) fn checked_body(&self) -> Result<String, String> {
        if let Some(refusal) = &self.refusal {
            return Err(refusal.clone());
        }
        if self.uploads.is_empty() {
            return checked_body(&self.body);
        }
        let body = self.body.replace("\r\n", "\n").trim().to_owned();
        if body.is_empty() {
            Ok(body)
        } else {
            checked_body(&body)
        }
    }
}

impl<S: Send + Sync> FromRequest<S> for CommentSubmission {
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let multipart = request
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("multipart/form-data"));
        if !multipart {
            let Form(pairs) = Form::<Vec<(String, String)>>::from_request(request, state)
                .await
                .map_err(IntoResponse::into_response)?;
            let mut fields: HashMap<String, String> = pairs.iter().cloned().collect();
            return Ok(Self {
                body: fields.remove("body").unwrap_or_default(),
                uploads: Vec::new(),
                refusal: None,
                fields,
                pairs,
            });
        }
        let mut multipart = Multipart::from_request(request, state)
            .await
            .map_err(IntoResponse::into_response)?;
        let mut submission = Self {
            body: String::new(),
            uploads: Vec::new(),
            refusal: None,
            fields: HashMap::new(),
            pairs: Vec::new(),
        };
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(IntoResponse::into_response)?
        {
            match field.name() {
                Some("body") => {
                    submission.body = field.text().await.map_err(IntoResponse::into_response)?;
                }
                Some("files") => {
                    let name = clean_name(field.file_name().unwrap_or_default());
                    let bytes = read_limited(field).await?;
                    if submission.refusal.is_some() {
                        continue;
                    }
                    let Some(bytes) = bytes else {
                        submission.refusal = Some(format!("Le fichier « {name} » dépasse 20 Mo."));
                        continue;
                    };
                    // A file input left empty still sends an empty part.
                    if bytes.is_empty() {
                        continue;
                    }
                    if submission.uploads.len() == MAX_FILES {
                        submission.refusal =
                            Some("Un commentaire peut porter au plus 10 fichiers.".to_owned());
                        continue;
                    }
                    match prepared(name, bytes) {
                        Ok(upload) => submission.uploads.push(upload),
                        Err(refusal) => submission.refusal = Some(refusal),
                    }
                }
                Some(name) if submission.pairs.len() < MAX_OTHER_FIELDS => {
                    let name = name.to_owned();
                    let value = field.text().await.map_err(IntoResponse::into_response)?;
                    submission.fields.insert(name.clone(), value.clone());
                    submission.pairs.push((name, value));
                }
                _ => {}
            }
        }
        if submission.refusal.is_some() {
            submission.uploads.clear();
        }
        Ok(submission)
    }
}

/// A field's bytes, or `None` past [`MAX_FILE_BYTES`] (the rest is skipped).
async fn read_limited(
    mut field: axum::extract::multipart::Field<'_>,
) -> Result<Option<Vec<u8>>, Response> {
    let mut bytes = Vec::new();
    let mut too_big = false;
    while let Some(chunk) = field.chunk().await.map_err(IntoResponse::into_response)? {
        if too_big || bytes.len() + chunk.len() > MAX_FILE_BYTES {
            too_big = true;
            bytes.clear();
            continue;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((!too_big).then_some(bytes))
}

/// The file recognized, a JPEG stripped of its metadata; or why it is
/// refused, in French.
fn prepared(name: String, bytes: Vec<u8>) -> Result<Upload, String> {
    let kind = recognize(&bytes).map_err(|refused| match refused {
        Refused::Heic => format!(
            "La photo « {name} » est au format HEIC, que la plupart des navigateurs n'affichent pas : envoyez-la en JPEG."
        ),
        Refused::Unknown => format!(
            "Le fichier « {name} » n'est pas accepté : seuls les photos (JPEG, PNG), le son (MP3, M4A, OGG) et les PDF le sont."
        ),
    })?;
    let bytes = match kind {
        FileKind::Jpeg => {
            strip_metadata(&bytes).map_err(|_| format!("La photo « {name} » est illisible."))?
        }
        FileKind::Png | FileKind::Mp3 | FileKind::M4a | FileKind::Ogg | FileKind::Pdf => bytes,
    };
    Ok(Upload { name, kind, bytes })
}

/// An original name as shown: its last path component, without control
/// characters, at most [`MAX_NAME_CHARS`] characters.
fn clean_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = last
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "fichier".to_owned()
    } else {
        name.to_owned()
    }
}

/// Stores `uploads` and records them on `comment`, within the comment's
/// transaction. If recording fails, the files already stored are removed.
///
/// # Errors
///
/// Returns the storage or database error.
pub(crate) async fn store_uploads(
    state: &AppState,
    conn: &mut PgConnection,
    community: CommunityId,
    subject: SubjectId,
    comment: CommentId,
    uploader: MembershipId,
    uploads: Vec<Upload>,
) -> Result<(), AppError> {
    let mut stored: Vec<StorageKey> = Vec::new();
    let result = async {
        for upload in uploads {
            let key = StorageKey::generate().map_err(AppError::internal)?;
            state
                .storage
                .put(&key, &upload.bytes)
                .await
                .map_err(AppError::internal)?;
            stored.push(key.clone());
            let size = i64::try_from(upload.bytes.len()).map_err(AppError::internal)?;
            let sha256 = digest(&SHA256, &upload.bytes);
            sqlx::query!(
                "insert into stored_files (community_id, purpose, subject_id, comment_id,
                                           uploaded_by_membership_id, storage_key, original_name,
                                           content_type, size_bytes, sha256)
                 values ($1, 'attachment', $2, $3, $4, $5, $6, $7, $8, $9)",
                community as CommunityId,
                subject as SubjectId,
                comment as CommentId,
                uploader as MembershipId,
                key.as_str(),
                upload.name,
                upload.kind.content_type(),
                size,
                sha256.as_ref()
            )
            .execute(&mut *conn)
            .await
            .map_err(AppError::internal)?;
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        remove_files(state, &stored).await;
    }
    result
}

/// Removes stored files; a failure is logged, never shown: the rows are
/// what the application trusts.
pub(crate) async fn remove_files(state: &AppState, keys: &[StorageKey]) {
    for key in keys {
        if let Err(error) = state.storage.delete(key).await {
            tracing::error!(%error, "attachment file not removed from storage");
        }
    }
}

/// How an attachment is shown under its comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Display {
    Image,
    Audio,
    Document,
}

/// An attachment as the page shows it.
#[derive(Debug, Clone)]
pub(crate) struct AttachmentView {
    pub(crate) id: StoredFileId,
    pub(crate) name: String,
    pub(crate) size: String,
    pub(crate) display: Display,
    pub(crate) uploader: MembershipId,
}

impl AttachmentView {
    pub(crate) fn is_image(&self) -> bool {
        self.display == Display::Image
    }

    pub(crate) fn is_audio(&self) -> bool {
        self.display == Display::Audio
    }
}

/// « 850 Ko », « 2,4 Mo ».
fn size_label(bytes: i64) -> String {
    if bytes < 1024 * 1024 {
        format!("{} Ko", (bytes + 1023) / 1024)
    } else {
        let tenths = (bytes * 10 + 512 * 1024) / (1024 * 1024);
        format!("{},{} Mo", tenths / 10, tenths % 10)
    }
}

/// The attachments still there of `comments`, by comment, oldest first.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn attachments_of(
    conn: &mut PgConnection,
    comments: &[CommentId],
) -> Result<Vec<(CommentId, AttachmentView)>, AppError> {
    let ids: Vec<uuid::Uuid> = comments.iter().map(|comment| comment.as_uuid()).collect();
    let rows = sqlx::query!(
        r#"select id as "id: StoredFileId", comment_id as "comment!: CommentId", original_name, content_type,
                  size_bytes, uploaded_by_membership_id as "uploader!: MembershipId"
           from stored_files
           where comment_id = any($1) and purpose = 'attachment' and deleted_at is null
           order by created_at, id"#,
        &ids[..]
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let display = match FileKind::from_content_type(&row.content_type) {
                Some(FileKind::Jpeg | FileKind::Png) => Display::Image,
                Some(FileKind::Mp3 | FileKind::M4a | FileKind::Ogg) => Display::Audio,
                Some(FileKind::Pdf) | None => Display::Document,
            };
            (
                row.comment,
                AttachmentView {
                    id: row.id,
                    name: row.original_name,
                    size: size_label(row.size_bytes),
                    display,
                    uploader: row.uploader,
                },
            )
        })
        .collect())
}

/// An attachment and what decides who may get it.
struct FileRow {
    key: String,
    name: String,
    content_type: String,
    subject: SubjectId,
    comment: CommentId,
    thread: CommentThread,
    uploader: MembershipId,
}

/// The attachment `file`, if `user` may read its comment; otherwise not
/// found, so its existence is not revealed.
async fn readable_file(
    conn: &mut PgConnection,
    community: &CurrentCommunity,
    user: &CurrentUser,
    file: StoredFileId,
) -> Result<(FileRow, Option<Viewer>), AppError> {
    let row = sqlx::query!(
        r#"select f.storage_key, f.original_name, f.content_type,
                  f.subject_id as "subject!: SubjectId", c.id as "comment: CommentId",
                  c.thread as "thread: CommentThread",
                  f.uploaded_by_membership_id as "uploader!: MembershipId"
           from stored_files f
           join comments c on c.id = f.comment_id
           where f.id = $1 and f.community_id = $2 and f.purpose = 'attachment'
             and f.deleted_at is null and c.deleted_at is null and c.hidden_at is null"#,
        file as StoredFileId,
        community.id as CommunityId
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(AppError::internal)?
    .ok_or(AppError::NotFound)?;
    let row = FileRow {
        key: row.storage_key,
        name: row.original_name,
        content_type: row.content_type,
        subject: row.subject,
        comment: row.comment,
        thread: row.thread,
        uploader: row.uploader,
    };
    if user.role == MembershipRole::Syndic {
        let allowed = row.thread == CommentThread::Syndic
            && syndic_may_see(&mut *conn, community.id, row.subject).await?;
        return if allowed {
            Ok((row, None))
        } else {
            Err(AppError::NotFound)
        };
    }
    let viewer = Viewer::of(&mut *conn, community.id, user)
        .await?
        .ok_or(AppError::NotFound)?;
    visible_subject(&mut *conn, community.id, viewer, row.subject).await?;
    Ok((row, Some(viewer)))
}

/// `GET /files/{file_id}`: the file, after the access check of its
/// comment. Served with its exact type, never sniffed, and sandboxed.
pub(crate) async fn download(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(file): Path<StoredFileId>,
) -> Result<Response, AppError> {
    let mut conn = state.db.acquire().await.map_err(AppError::internal)?;
    let (row, _) = readable_file(&mut conn, &community, &user, file).await?;
    drop(conn);
    let key = StorageKey::parse(&row.key).ok_or(AppError::NotFound)?;
    let bytes = state.storage.get(&key).await.map_err(AppError::internal)?;
    Ok((
        [
            (CONTENT_TYPE, row.content_type),
            (X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (
                CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox".to_owned(),
            ),
            (CACHE_CONTROL, "private, max-age=3600".to_owned()),
            (CONTENT_DISPOSITION, disposition(&row.name)),
        ],
        Body::from(bytes),
    )
        .into_response())
}

/// `inline` with the original name: an ASCII fallback, and the exact name
/// encoded as RFC 6266 allows.
fn disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || " .-_()".contains(character) {
                character
            } else {
                '_'
            }
        })
        .collect();
    let encoded = percent_encode(name);
    format!("inline; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// `POST /files/{file_id}/delete`: the uploader or a CS member removes an
/// attachment; the subject's history keeps a trace.
pub(crate) async fn delete_attachment(
    State(state): State<AppState>,
    community: CurrentCommunity,
    user: CurrentUser,
    Path(file): Path<StoredFileId>,
) -> Result<Response, AppError> {
    let mut tx = state.db.begin().await.map_err(AppError::internal)?;
    let (row, viewer) = readable_file(&mut tx, &community, &user, file).await?;
    let is_cs = viewer.is_some_and(|viewer| viewer.is_cs);
    if row.uploader != user.membership_id && !is_cs {
        return Err(AppError::Forbidden);
    }
    sqlx::query!(
        "update stored_files set deleted_at = now(), deleted_by_membership_id = $2
         where id = $1 and deleted_at is null",
        file as StoredFileId,
        user.membership_id as MembershipId
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    let actor_kind = if user.role == MembershipRole::Syndic {
        "syndic_link"
    } else {
        "member"
    };
    sqlx::query!(
        "insert into subject_events (community_id, subject_id, actor_kind, actor_membership_id,
                                     kind, data)
         values ($1, $2, $3::text::actor_kind, $4, 'attachment_deleted', $5)",
        community.id as CommunityId,
        row.subject as SubjectId,
        actor_kind,
        user.membership_id as MembershipId,
        json!({ "file_id": file, "name": row.name })
    )
    .execute(&mut *tx)
    .await
    .map_err(AppError::internal)?;
    tx.commit().await.map_err(AppError::internal)?;
    if let Some(key) = StorageKey::parse(&row.key) {
        remove_files(&state, &[key]).await;
    }
    Ok(Redirect::to(&format!(
        "/subjects/{}#comment-{}",
        row.subject, row.comment
    ))
    .into_response())
}

/// Deletes every attachment of `comment`, its author having deleted it:
/// rows marked within the transaction, files removed by the caller once it
/// commits, with the keys returned.
///
/// # Errors
///
/// Returns the database error.
pub(crate) async fn delete_comment_files(
    conn: &mut PgConnection,
    comment: CommentId,
    by: MembershipId,
) -> Result<Vec<StorageKey>, AppError> {
    let keys = sqlx::query_scalar!(
        "update stored_files set deleted_at = now(), deleted_by_membership_id = $2
         where comment_id = $1 and deleted_at is null
         returning storage_key",
        comment as CommentId,
        by as MembershipId
    )
    .fetch_all(conn)
    .await
    .map_err(AppError::internal)?;
    Ok(keys
        .iter()
        .filter_map(|key| StorageKey::parse(key))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_keeps_only_its_last_component_and_no_control_character() {
        assert_eq!(clean_name("C:\\Users\\Ana\\devis.pdf"), "devis.pdf");
        assert_eq!(clean_name("../../photo\u{0}.jpg"), "photo.jpg");
        assert_eq!(clean_name("  "), "fichier");
        assert_eq!(clean_name(&"a".repeat(300)).chars().count(), MAX_NAME_CHARS);
    }

    #[test]
    fn sizes_read_in_kilobytes_then_megabytes() {
        assert_eq!(size_label(1), "1 Ko");
        assert_eq!(size_label(850 * 1024), "850 Ko");
        assert_eq!(size_label(2_516_582), "2,4 Mo");
    }

    #[test]
    fn the_download_name_is_never_raw_in_the_header() {
        assert_eq!(
            disposition("Devis été \"final\".pdf"),
            "inline; filename=\"Devis _t_ _final_.pdf\"; filename*=UTF-8''Devis%20%C3%A9t%C3%A9%20%22final%22.pdf"
        );
    }
}
