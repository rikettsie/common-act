//! Importing the building's lots and owners from the CS's CSV file.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a test failure"
)]

mod support;

use axum::Router;
use axum::http::StatusCode;
use serde_json::Value;
use sqlx::PgPool;
use support::web::{Reply, app, get, post_file, post_form, sign_in};
use uuid::Uuid;

const FILE: &str = "lot;description;tantiemes;nom;prenom;email\n\
                    1;Appartement;420;Martin;Alice;alice@example.test\n\
                    C1;Cave;15;Martin;Alice;alice@example.test\n\
                    2;Appartement;300;Durand;Bob;bob@example.test\n\
                    3;Local commercial;100;;;\n";

struct Cs {
    community: support::Community,
    membership: Uuid,
    cookie: String,
    app: Router,
}

/// A community opened as 0011 does: its general key and one CS member.
async fn community_with_cs(db: &PgPool) -> Cs {
    let community = support::community(db, "demo").await;
    sqlx::query(
        "insert into tantieme_keys (community_id, code, label) values ($1, 'general', 'Tantièmes généraux')",
    )
    .bind(community.id)
    .execute(db)
    .await
    .unwrap();
    let membership = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, membership)
        .await
        .unwrap();
    let cookie = sign_in(db, membership).await;
    Cs {
        community,
        membership,
        cookie,
        app: app(db),
    }
}

impl Cs {
    async fn preview(&self, file: &str) -> Reply {
        post_file(
            &self.app,
            "demo",
            "/lots/import",
            &self.cookie,
            file.as_bytes(),
        )
        .await
    }

    async fn confirm(&self, file: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/lots/import/confirm",
            &self.cookie,
            &[("csv", file)],
        )
        .await
    }
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

#[sqlx::test]
async fn preview_shows_the_file_and_stores_nothing(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let reply = cs.preview(FILE).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.body.contains("4 lots, 2 propriétaires"),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("835 tantièmes généraux au total"));
    assert!(reply.body.contains("Alice Martin (alice@example.test)"));
    assert!(reply.body.contains("<textarea name=\"csv\" hidden>"));
    assert_eq!(count(&db, "select count(*) from lots").await, 0);
    assert_eq!(count(&db, "select count(*) from users").await, 2);
}

#[sqlx::test]
async fn confirming_stores_lots_owners_and_history(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let reply = cs.confirm(FILE).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/lots"));

    assert_eq!(count(&db, "select count(*) from lots").await, 4);
    assert_eq!(
        count(&db, "select sum(amount)::bigint from lot_tantiemes").await,
        835
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from lot_ownerships where upper(valid_during) is null"
        )
        .await,
        3
    );
    assert_eq!(
        count(
            &db,
            "select count(*) from memberships where status = 'listed' and invited_at is null"
        )
        .await,
        2
    );
    assert_eq!(count(&db, "select count(*) from jobs").await, 0, "no email");

    let events: Vec<(String, Value)> =
        sqlx::query_as("select kind, data from community_events order by id")
            .fetch_all(&db)
            .await
            .unwrap();
    assert_eq!(events.len(), 4);
    assert!(events.iter().all(|(kind, _)| kind == "lot_added"));
    let history = format!("{events:?}");
    assert!(!history.contains("example.test") && !history.contains("Martin"));

    let page = get(&cs.app, "demo", "/lots", Some(&cs.cookie)).await;
    assert!(page.body.contains("Total : 835 tantièmes"));
    assert!(page.body.contains("invitation pas encore envoyée"));
}

#[sqlx::test]
async fn cs_member_listed_in_the_file_keeps_their_membership(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let file = "lot;description;tantiemes;nom;prenom;email\n\
                5;;250;Autre;Nom;CS@example.test\n";
    let preview = cs.preview(file).await;
    assert!(
        preview
            .body
            .contains("a déjà un compte au nom de Test User : ce nom est conservé"),
        "{}",
        preview.body
    );
    cs.confirm(file).await;

    let (owner, status): (Uuid, String) = sqlx::query_as(
        "select o.owner_membership_id, m.status::text from lot_ownerships o
         join memberships m on m.id = o.owner_membership_id",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(owner, cs.membership);
    assert_eq!(status, "active");
    assert_eq!(count(&db, "select count(*) from memberships").await, 1);
    assert_eq!(
        count(&db, "select count(*) from users where last_name = 'User'").await,
        2,
        "the account's name is unchanged (the admin is the other one)"
    );
}

#[sqlx::test]
async fn invalid_file_lists_its_errors_and_stores_nothing(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let file = "lot;description;tantiemes;nom;prenom;email\n\
                1;;420;Martin;Alice;alice@example.test\n\
                1;;12,5;;;\n";
    let reply = cs.preview(file).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Ligne 3 : Le lot 1 figure déjà ligne 2."),
        "{}",
        reply.body
    );
    assert!(reply.body.contains("Ligne 3 : Tantièmes invalides"));
    assert_eq!(count(&db, "select count(*) from lots").await, 0);
}

#[sqlx::test]
async fn tampered_confirmation_is_checked_again(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let reply = cs
        .confirm("lot;description;tantiemes;nom;prenom;email\n1;;-5;;;\n")
        .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&db, "select count(*) from lots").await, 0);
}

#[sqlx::test]
async fn second_import_is_refused(db: PgPool) {
    let cs = community_with_cs(&db).await;
    cs.confirm(FILE).await;

    let form = get(&cs.app, "demo", "/lots/import", Some(&cs.cookie)).await;
    assert!(form.body.contains("déjà enregistrés"));
    let preview = cs.preview(FILE).await;
    assert_eq!(preview.status, StatusCode::UNPROCESSABLE_ENTITY);
    let again = cs.confirm(FILE).await;
    assert_eq!(again.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&db, "select count(*) from lots").await, 4);
}

#[sqlx::test]
async fn member_with_another_role_cannot_be_imported_as_owner(db: PgPool) {
    let cs = community_with_cs(&db).await;
    support::syndic(&db, cs.community.id, "syndic@example.test").await;
    let file = "lot;description;tantiemes;nom;prenom;email\n\
                1;;420;Cabinet;Gestion;syndic@example.test\n";
    let reply = cs.preview(file).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("déjà membre de la copropriété comme co-membre ou contact du Syndic")
    );
    let confirmed = cs.confirm(file).await;
    assert_eq!(confirmed.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(count(&db, "select count(*) from lots").await, 0);
}

#[sqlx::test]
async fn sending_no_file_asks_for_one(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let reply = cs.preview("").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(reply.body.contains("Choisissez un fichier."));
}

#[sqlx::test]
async fn template_can_be_downloaded(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let reply = get(
        &cs.app,
        "demo",
        "/lots/import/template.csv",
        Some(&cs.cookie),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.body,
        "\u{feff}lot;description;tantiemes;nom;prenom;email;telephones\r\n"
    );
}

#[sqlx::test]
async fn owner_outside_the_cs_cannot_import(db: PgPool) {
    let cs = community_with_cs(&db).await;
    let owner = support::owner(&db, cs.community.id, "owner@example.test").await;
    let cookie = sign_in(&db, owner).await;
    let reply = post_form(
        &cs.app,
        "demo",
        "/lots/import/confirm",
        &cookie,
        &[("csv", FILE)],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(count(&db, "select count(*) from lots").await, 0);
}
