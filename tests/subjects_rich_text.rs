//! A subject's description, lightly formatted (0054): links, lists, bold
//! and italics, the rest escaped; and documents sent with a new subject.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, send, sign_in};
use uuid::Uuid;

const DESCRIPTION: &str = "Voir [l'étape 2](/subjects/abc) et https://example.org/plan.\n\n\
Cette étape consiste à :\n- mettre à jour ;\n- **corriger** les *coquilles*.\n\n\
<script>alert(1)</script> [piège](javascript:alert(1))";

async fn subject_with(db: &PgPool, community: Uuid, author: Uuid, description: &str) -> Uuid {
    let subject = support::public_subject(db, community, author, "Règlement", 1, true).await;
    sqlx::query("update subjects set description = $2 where id = $1")
        .bind(subject)
        .bind(description)
        .execute(db)
        .await
        .unwrap();
    subject
}

#[sqlx::test]
async fn the_description_shows_links_lists_bold_and_italics(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let subject = subject_with(&db, community.id, alice, DESCRIPTION).await;

    let page = get(
        &app(&db),
        "demo",
        &format!("/subjects/{subject}"),
        Some(&sign_in(&db, alice).await),
    )
    .await;
    let body = page.body;
    assert!(
        body.contains(r#"<a href="/subjects/abc">l&#39;étape 2</a>"#),
        "{body}"
    );
    assert!(body.contains(
        r#"<a href="https://example.org/plan" target="_blank" rel="noopener noreferrer">https://example.org/plan</a>."#
    ));
    assert!(body.contains("<ul><li>mettre à jour ;</li><li><strong>corriger</strong> les <em>coquilles</em>.</li></ul>"));
    assert!(
        body.contains("&#60;script&#62;alert(1)&#60;/script&#62;"),
        "HTML stays text"
    );
    assert!(!body.contains("href=\"javascript:"), "no script link");
}

#[sqlx::test]
async fn the_shared_page_shows_the_same_formatting(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let subject = subject_with(&db, community.id, alice, DESCRIPTION).await;
    let token: Uuid = sqlx::query_scalar(
        "update subjects set permalink_token = gen_random_uuid() where id = $1 returning permalink_token",
    )
    .bind(subject)
    .fetch_one(&db)
    .await
    .unwrap();
    let page = get(&app(&db), "demo", &format!("/p/{token}"), None).await;
    assert!(
        page.body.contains("<strong>corriger</strong>"),
        "{}",
        page.body
    );
}

/// A multipart form with text fields and PDF files named `name-N.pdf`.
async fn create_with_files(db: &PgPool, member: Uuid, files: usize) -> Reply {
    let boundary = "new-subject-7c1e";
    let mut body = Vec::new();
    for (name, value) in [
        ("title", "Refonte du règlement"),
        ("description", "Étape 1 : mise à jour."),
        ("visibility", "public"),
    ] {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    for index in 1..=files {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"projet-{index}.pdf\"\r\n\
                 Content-Type: application/pdf\r\n\r\n%PDF-1.4 projet {index}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    send(
        &app(db),
        "POST",
        "demo",
        "/subjects/new",
        Some(&sign_in(db, member).await),
        Some((&format!("multipart/form-data; boundary={boundary}"), body)),
    )
    .await
}

#[sqlx::test]
async fn documents_sent_with_a_new_subject_go_with_a_comment_of_its_author(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;

    let reply = create_with_files(&db, alice, 2).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let files: Vec<(Uuid, String)> = sqlx::query_as(
        "select c.author_membership_id, f.original_name
         from stored_files f join comments c on c.id = f.comment_id
         join subjects s on s.id = f.subject_id
         where s.title = 'Refonte du règlement' order by f.original_name",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(
        files,
        vec![
            (alice, "projet-1.pdf".to_owned()),
            (alice, "projet-2.pdf".to_owned())
        ]
    );
}

#[sqlx::test]
async fn more_than_five_documents_at_creation_are_refused(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;

    let reply = create_with_files(&db, alice, 6).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("5 fichiers au plus"), "{}", reply.body);
    let subjects: i64 = sqlx::query_scalar("select count(*) from subjects")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(subjects, 0, "nothing is created");
}

#[sqlx::test]
async fn a_new_subject_without_documents_still_works_as_a_plain_form(db: PgPool) {
    let community = support::community(&db, "demo").await;
    let alice = support::owner(&db, community.id, "alice@example.test").await;
    let reply = support::web::post_form(
        &app(&db),
        "demo",
        "/subjects/new",
        &sign_in(&db, alice).await,
        &[
            ("title", "Interphone"),
            ("description", "En panne."),
            ("visibility", "public"),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
}
