//! Attachments (0036): files joined to a comment, recognized by their
//! content, stripped of their location when they are JPEG photos, served
//! only to whoever may read the comment, and deleted by their uploader or
//! the CS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, COOKIE, HOST};
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send, sign_in};
use tower::ServiceExt;
use uuid::Uuid;

/// Alice wrote « Interphone »; Bob is the CS; Dan is another owner; the
/// Syndic sees the subject.
struct Building {
    alice: Uuid,
    bob: Uuid,
    dan: Uuid,
    syndic: Uuid,
    subject: Uuid,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let alice = support::owner(db, community.id, "alice@example.test").await;
    let bob = support::owner(db, community.id, "bob@example.test").await;
    let dan = support::owner(db, community.id, "dan@example.test").await;
    support::cs_mandate(db, &community, bob).await.unwrap();
    let syndic = support::syndic(db, community.id, "gestion@cabinet.test").await;
    let subject = support::public_subject(db, community.id, alice, "Interphone", 3, true).await;
    sqlx::query("update subjects set syndic_visible_at = now() where id = $1")
        .bind(subject)
        .execute(db)
        .await
        .unwrap();
    Building {
        alice,
        bob,
        dan,
        syndic,
        subject,
    }
}

/// A photo taken upright on a phone: orientation 6, and a GPS position.
fn phone_photo() -> Vec<u8> {
    let mut tiff = vec![b'I', b'I', 42, 0, 8, 0, 0, 0, 2, 0];
    tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
    tiff.extend_from_slice(&[0x25, 0x88, 4, 0, 1, 0, 0, 0, 38, 0, 0, 0]);
    tiff.extend_from_slice(&[0, 0, 0, 0]);
    tiff.extend_from_slice(b"GPS 48.8566N 2.3522E");
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend_from_slice(&tiff);
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg.extend_from_slice(&u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    jpeg.extend_from_slice(&exif);
    jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 63, 0]);
    jpeg.extend_from_slice(&[0x12, 0x34, 0x56, 0xFF, 0xD9]);
    jpeg
}

const PDF: &[u8] = b"%PDF-1.4\n%devis\n";

/// Posts a multipart comment with `body` and `files` (name, content).
async fn post_with_files(
    db: &PgPool,
    member: Uuid,
    path: &str,
    body: &str,
    files: &[(&str, &[u8])],
) -> Reply {
    let boundary = "attachment-boundary-42";
    let mut payload =
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"body\"\r\n\r\n{body}\r\n")
            .into_bytes();
    for (name, content) in files {
        payload.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        payload.extend_from_slice(content);
        payload.extend_from_slice(b"\r\n");
    }
    payload.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let cookie = sign_in(db, member).await;
    send(
        &app(db),
        "POST",
        "demo",
        path,
        Some(&cookie),
        Some((
            &format!("multipart/form-data; boundary={boundary}"),
            payload,
        )),
    )
    .await
}

/// A download, as raw bytes and headers.
struct Download {
    status: StatusCode,
    content_type: Option<String>,
    security_policy: Option<String>,
    bytes: Vec<u8>,
}

async fn download(db: &PgPool, member: Uuid, file: Uuid) -> Download {
    let cookie = sign_in(db, member).await;
    let response = app(db)
        .oneshot(
            Request::get(format!("/files/{file}"))
                .header(HOST, "demo.localhost")
                .header(COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    };
    let content_type = header(CONTENT_TYPE.as_str());
    let security_policy = header("content-security-policy");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    Download {
        status,
        content_type,
        security_policy,
        bytes,
    }
}

async fn files_of(db: &PgPool) -> Vec<(Uuid, String, i64)> {
    sqlx::query_as(
        "select id, content_type, size_bytes from stored_files
         where deleted_at is null order by created_at",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

impl Building {
    fn comments(&self) -> String {
        format!("/subjects/{}/comments", self.subject)
    }

    async fn page(&self, db: &PgPool, member: Uuid) -> String {
        let cookie = sign_in(db, member).await;
        get(
            &app(db),
            "demo",
            &format!("/subjects/{}", self.subject),
            Some(&cookie),
        )
        .await
        .body
    }
}

#[sqlx::test]
async fn a_photo_joins_a_comment_without_its_location(db: PgPool) {
    let building = building(&db).await;
    let reply = post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Voici la fuite.",
        &[("IMG_0042.jpg", &phone_photo())],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let files = files_of(&db).await;
    assert_eq!(files.len(), 1);
    let (file, content_type, _) = &files[0];
    assert_eq!(content_type, "image/jpeg");
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains(&format!("/files/{file}"))
    );
    let photo = download(&db, building.dan, *file).await;
    assert_eq!(photo.status, StatusCode::OK);
    assert_eq!(photo.content_type.as_deref(), Some("image/jpeg"));
    assert!(photo.security_policy.unwrap().contains("sandbox"));
    assert!(
        !photo.bytes.windows(3).any(|window| window == b"GPS"),
        "no location"
    );
    assert!(
        photo.bytes.ends_with(&[0x12, 0x34, 0x56, 0xFF, 0xD9]),
        "the image intact"
    );
}

#[sqlx::test]
async fn a_comment_may_be_a_file_alone_but_not_empty(db: PgPool) {
    let building = building(&db).await;
    let reply = post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "",
        &[("devis.pdf", PDF)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(files_of(&db).await[0].1, "application/pdf");
    let empty = post_with_files(&db, building.alice, &building.comments(), " ", &[]).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test]
async fn heic_photos_and_other_files_are_refused_and_nothing_is_kept(db: PgPool) {
    let building = building(&db).await;
    let mut heic = vec![0, 0, 0, 24];
    heic.extend_from_slice(b"ftypheic");
    heic.extend_from_slice(&[0; 12]);
    let reply = post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Photo",
        &[("devis.pdf", PDF), ("IMG_1.HEIC", &heic)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("envoyez-la en JPEG"), "{}", reply.body);
    let program = post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Facture",
        &[("facture.pdf", b"MZ\x90\0this is a program")],
    )
    .await;
    assert_eq!(program.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        program.body.contains("n&#39;est pas accepté"),
        "{}",
        program.body
    );
    assert!(files_of(&db).await.is_empty());
    let comments: i64 = sqlx::query_scalar("select count(*) from comments")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(comments, 0, "the comment is not posted either");
}

#[sqlx::test]
async fn at_most_ten_files_of_twenty_megabytes(db: PgPool) {
    let building = building(&db).await;
    let eleven: Vec<(&str, &[u8])> = (0..11).map(|_| ("devis.pdf", PDF)).collect();
    let reply = post_with_files(&db, building.alice, &building.comments(), "Devis", &eleven).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("10 fichiers"));
    let mut big = PDF.to_vec();
    big.resize(20 * 1024 * 1024 + 1, b' ');
    let reply = post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Plan",
        &[("plan.pdf", &big)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("20 Mo"));
    assert!(files_of(&db).await.is_empty());
}

#[sqlx::test]
async fn the_syndic_gets_only_the_files_of_their_own_thread(db: PgPool) {
    let building = building(&db).await;
    post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Entre nous",
        &[("photo.pdf", PDF)],
    )
    .await;
    let thread = format!("/subjects/{}/syndic-thread", building.subject);
    let reply = post_with_files(
        &db,
        building.syndic,
        &thread,
        "Notre devis",
        &[("devis.pdf", PDF)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let files = files_of(&db).await;
    let (members_file, syndic_file) = (files[0].0, files[1].0);
    assert_eq!(
        download(&db, building.syndic, members_file).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        download(&db, building.syndic, syndic_file).await.status,
        StatusCode::OK
    );
    assert_eq!(
        download(&db, building.dan, syndic_file).await.status,
        StatusCode::OK,
        "members see the thread"
    );
}

#[sqlx::test]
async fn the_uploader_or_the_cs_deletes_a_file_and_the_history_says_so(db: PgPool) {
    let building = building(&db).await;
    post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Deux devis",
        &[("a.pdf", PDF), ("b.pdf", PDF)],
    )
    .await;
    let files = files_of(&db).await;
    let delete = |member: Uuid, file: Uuid| {
        let db = db.clone();
        async move {
            let cookie = sign_in(&db, member).await;
            post_form(
                &app(&db),
                "demo",
                &format!("/files/{file}/delete"),
                &cookie,
                &[],
            )
            .await
        }
    };
    assert_eq!(
        delete(building.dan, files[0].0).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        delete(building.alice, files[0].0).await.status,
        StatusCode::SEE_OTHER
    );
    assert_eq!(
        delete(building.bob, files[1].0).await.status,
        StatusCode::SEE_OTHER
    );
    assert!(files_of(&db).await.is_empty());
    assert_eq!(
        download(&db, building.dan, files[0].0).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(
        building
            .page(&db, building.dan)
            .await
            .contains("Pièce jointe « a.pdf » supprimée")
    );
}

#[sqlx::test]
async fn deleting_a_comment_deletes_its_files(db: PgPool) {
    let building = building(&db).await;
    post_with_files(
        &db,
        building.alice,
        &building.comments(),
        "Devis",
        &[("a.pdf", PDF)],
    )
    .await;
    let file = files_of(&db).await[0].0;
    let comment: Uuid = sqlx::query_scalar("select id from comments")
        .fetch_one(&db)
        .await
        .unwrap();
    let cookie = sign_in(&db, building.alice).await;
    post_form(
        &app(&db),
        "demo",
        &format!("/subjects/{}/comments/{comment}/delete", building.subject),
        &cookie,
        &[],
    )
    .await;
    assert!(files_of(&db).await.is_empty());
    assert_eq!(
        download(&db, building.alice, file).await.status,
        StatusCode::NOT_FOUND
    );
}
