//! An owner joins or declines from the link in email 01.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_empty, send, send_queued_emails, sign_in};
use uuid::Uuid;

struct Invited {
    app: Router,
    alice: Uuid,
    token: String,
}

/// Alice, owner of lot 12, invited by the CS; returns the token of her email.
async fn invited(db: &PgPool) -> Invited {
    let community = support::community(db, "demo").await;
    support::data_controller(db, community.id).await;
    support::community(db, "autre").await;
    let cs = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let alice = support::listed_owner(db, community.id, "alice@example.test").await;
    sqlx::query("update users set first_name = 'Alice' where email = 'alice@example.test'")
        .execute(db)
        .await
        .unwrap();
    let flat = support::lot(db, community.id, "12", 420).await;
    support::ownership(db, community.id, flat, alice, "2020-01-01", None).await;
    let app = app(db);
    let cookie = sign_in(db, cs).await;
    post_empty(&app, "demo", &format!("/owners/{alice}/invite"), &cookie).await;
    let email = send_queued_emails(db)
        .await
        .pop()
        .expect("an invitation email");
    let marker = "/invitation/";
    let start = email.text.find(marker).unwrap() + marker.len();
    Invited {
        app,
        alice,
        token: email.text[start..start + 64].to_owned(),
    }
}

impl Invited {
    async fn post(&self, subdomain: &str, path: &str, form: &str) -> Reply {
        send(
            &self.app,
            "POST",
            subdomain,
            path,
            None,
            Some((
                "application/x-www-form-urlencoded",
                form.as_bytes().to_vec(),
            )),
        )
        .await
    }

    async fn join(&self) -> Reply {
        self.post(
            "demo",
            &format!("/invitation/{}", self.token),
            "privacy_read=yes",
        )
        .await
    }

    async fn decline(&self) -> Reply {
        self.post("demo", &format!("/invitation/{}/decline", self.token), "")
            .await
    }
}

async fn membership(db: &PgPool, id: Uuid) -> (String, bool, bool) {
    sqlx::query_as(
        "select status::text, joined_at is not null, do_not_contact from memberships where id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[sqlx::test]
async fn opening_the_link_changes_nothing(db: PgPool) {
    let invited = invited(&db).await;
    let page = get(
        &invited.app,
        "demo",
        &format!("/invitation/{}", invited.token),
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("Bienvenue, Alice"));
    assert!(page.body.contains("name=\"privacy_read\""));
    assert!(page.body.contains("href=\"/privacy\""));
    let decline = get(
        &invited.app,
        "demo",
        &format!("/invitation/{}/decline", invited.token),
        None,
    )
    .await;
    assert_eq!(decline.status, StatusCode::OK);
    assert_eq!(membership(&db, invited.alice).await.0, "invited");
    assert_eq!(
        count(&db, "select count(*) from tokens where used_at is not null").await,
        0
    );
}

#[sqlx::test]
async fn joining_requires_reading_the_privacy_notice(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited
        .post("demo", &format!("/invitation/{}", invited.token), "")
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Cochez la case"));
    assert_eq!(membership(&db, invited.alice).await.0, "invited");
}

#[sqlx::test]
async fn joining_activates_the_membership_and_signs_in(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited.join().await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/"));
    assert_eq!(
        membership(&db, invited.alice).await,
        ("active".to_owned(), true, false)
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from community_events where kind = 'member_joined'"
        )
        .await,
        1
    );

    let cookie = reply.set_cookie.unwrap();
    let session = cookie.split(';').next().unwrap();
    let home = get(&invited.app, "demo", "/", Some(session)).await;
    assert!(
        home.body.contains("Connecté avec le compte de Alice"),
        "{}",
        home.body
    );
}

#[sqlx::test]
async fn the_link_works_only_once(db: PgPool) {
    let invited = invited(&db).await;
    invited.join().await;
    let again = invited.join().await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert!(again.body.contains("Ce lien ne fonctionne plus"));
}

#[sqlx::test]
async fn declining_means_never_contacted_again(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited.decline().await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("vous ne serez plus contacté"));
    assert_eq!(
        membership(&db, invited.alice).await,
        ("declined".to_owned(), false, true)
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from community_events where kind = 'member_declined'"
        )
        .await,
        1
    );
    assert_eq!(invited.join().await.status, StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn expired_link_does_not_work(db: PgPool) {
    let invited = invited(&db).await;
    sqlx::query(
        "update tokens set created_at = now() - interval '15 days',
             expires_at = now() - interval '1 day'",
    )
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(invited.join().await.status, StatusCode::NOT_FOUND);
    assert_eq!(membership(&db, invited.alice).await.0, "invited");
}

#[sqlx::test]
async fn link_does_not_work_on_another_community(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited
        .post(
            "autre",
            &format!("/invitation/{}", invited.token),
            "privacy_read=yes",
        )
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(membership(&db, invited.alice).await.0, "invited");
}

#[sqlx::test]
async fn malformed_link_shows_the_same_page(db: PgPool) {
    let invited = invited(&db).await;
    let reply = get(&invited.app, "demo", "/invitation/not-a-token", None).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(reply.body.contains("Ce lien ne fonctionne plus"));
}
