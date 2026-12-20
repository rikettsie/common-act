//! An invited co-member accepts, or says « ce n'est pas moi ».

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_form, send, send_queued_emails, sign_in};
use uuid::Uuid;

struct Invited {
    app: Router,
    owner: Uuid,
    token: String,
}

/// Alice, active owner, invited Bob as co-member; returns Bob's token.
async fn invited(db: &PgPool) -> Invited {
    let community = support::community(db, "demo").await;
    let owner = support::owner(db, community.id, "alice@example.test").await;
    sqlx::query("update users set first_name = 'Alice', last_name = 'Martin' where email = 'alice@example.test'")
        .execute(db)
        .await
        .unwrap();
    let app = app(db);
    let cookie = sign_in(db, owner).await;
    post_form(
        &app,
        "demo",
        "/household/co-member",
        &cookie,
        &[
            ("first_name", "Bob"),
            ("last_name", "Martin"),
            ("email", "bob@example.test"),
        ],
    )
    .await;
    let email = send_queued_emails(db).await.pop().expect("email 02");
    let marker = "/invitation/";
    let start = email.text.find(marker).unwrap() + marker.len();
    Invited {
        app,
        owner,
        token: email.text[start..start + 64].to_owned(),
    }
}

impl Invited {
    async fn post(&self, path: &str, form: &str) -> Reply {
        send(
            &self.app,
            "POST",
            "demo",
            path,
            None,
            Some((
                "application/x-www-form-urlencoded",
                form.as_bytes().to_vec(),
            )),
        )
        .await
    }
}

async fn co_member(db: &PgPool) -> (String, bool) {
    sqlx::query_as("select status::text, do_not_contact from memberships where role = 'co_member'")
        .fetch_one(db)
        .await
        .unwrap()
}

#[sqlx::test]
async fn pages_speak_to_a_co_member(db: PgPool) {
    let invited = invited(&db).await;
    let join = get(
        &invited.app,
        "demo",
        &format!("/invitation/{}", invited.token),
        None,
    )
    .await;
    assert!(
        join.body
            .contains("Alice Martin vous propose de devenir co-membre de son foyer")
    );
    assert!(join.body.contains("Accepter"));
    assert!(join.body.contains("Ce n'est pas moi"));
    let decline = get(
        &invited.app,
        "demo",
        &format!("/invitation/{}/decline", invited.token),
        None,
    )
    .await;
    assert!(decline.body.contains("ne pourra plus y être ajoutée"));
    assert_eq!(co_member(&db).await.0, "invited");
}

#[sqlx::test]
async fn accepting_makes_them_a_co_member_of_the_household(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited
        .post(
            &format!("/invitation/{}", invited.token),
            "privacy_read=yes",
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(co_member(&db).await, ("active".to_owned(), false));

    let session = reply.set_cookie.unwrap();
    let session = session.split(';').next().unwrap();
    let household = get(&invited.app, "demo", "/household", Some(session)).await;
    assert!(
        household
            .body
            .contains("Vous êtes co-membre du foyer de Alice Martin")
    );

    let owner_cookie = sign_in(&db, invited.owner).await;
    let owner_view = get(&invited.app, "demo", "/household", Some(&owner_cookie)).await;
    assert!(
        owner_view
            .body
            .contains("Bob Martin a rejoint votre foyer comme co-membre")
    );
}

#[sqlx::test]
async fn not_me_is_final(db: PgPool) {
    let invited = invited(&db).await;
    let reply = invited
        .post(&format!("/invitation/{}/decline", invited.token), "")
        .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(co_member(&db).await, ("declined".to_owned(), true));
    let again = invited
        .post(
            &format!("/invitation/{}", invited.token),
            "privacy_read=yes",
        )
        .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}
