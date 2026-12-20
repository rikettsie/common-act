//! The community's settings, edited by the CS.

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
use support::web::{Reply, app, get, post_form, sign_in};
use uuid::Uuid;

struct Building {
    community: support::Community,
    app: Router,
    cs_cookie: String,
}

async fn building(db: &PgPool) -> Building {
    let community = support::community(db, "demo").await;
    let cs: Uuid = support::owner(db, community.id, "cs@example.test").await;
    support::cs_mandate(db, &community, cs).await.unwrap();
    let cs_cookie = sign_in(db, cs).await;
    Building {
        community,
        app: app(db),
        cs_cookie,
    }
}

impl Building {
    async fn save(&self, name: &str, address: &str, welcome: &str, firm: &str) -> Reply {
        post_form(
            &self.app,
            "demo",
            "/settings/identity",
            &self.cs_cookie,
            &[
                ("name", name),
                ("address", address),
                ("welcome_text", welcome),
                ("syndic_name", firm),
            ],
        )
        .await
    }
}

async fn events(db: &PgPool) -> Vec<Value> {
    sqlx::query_scalar(
        "select data from community_events where kind = 'setting_changed' order by id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

#[sqlx::test]
async fn changes_are_saved_and_each_recorded_with_old_and_new_values(db: PgPool) {
    let building = building(&db).await;
    let reply = building
        .save(
            "Résidence Démo",
            "1 rue de la Paix",
            "Bienvenue.\r\n\r\nAG le 3 juin.",
            "Cabinet Gestion",
        )
        .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    let (name, welcome, firm): (String, String, String) =
        sqlx::query_as("select name, welcome_text, syndic_name from communities where id = $1")
            .bind(building.community.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(name, "Résidence Démo");
    assert_eq!(welcome, "Bienvenue.\n\nAG le 3 juin.");
    assert_eq!(firm, "Cabinet Gestion");

    let recorded = events(&db).await;
    let fields: Vec<&str> = recorded
        .iter()
        .map(|data| data["field"].as_str().unwrap())
        .collect();
    assert_eq!(fields, ["name", "address", "welcome_text", "syndic_name"]);
    assert_eq!(recorded[0]["old"], "demo");
    assert_eq!(recorded[0]["new"], "Résidence Démo");
}

#[sqlx::test]
async fn saving_unchanged_values_records_nothing(db: PgPool) {
    let building = building(&db).await;
    building.save("Résidence Démo", "", "", "").await;
    let before = events(&db).await.len();
    let reply = building.save(" Résidence Démo ", "", "", "").await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(events(&db).await.len(), before);
}

#[sqlx::test]
async fn empty_name_or_too_long_values_are_refused(db: PgPool) {
    let building = building(&db).await;
    let long_address = "a".repeat(301);
    let reply = building.save(" ", &long_address, "", "").await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        reply
            .body
            .contains("Le nom de la copropriété est obligatoire.")
    );
    assert!(reply.body.contains("Adresse : 300 caractères au plus."));
    assert!(events(&db).await.is_empty());
}

#[sqlx::test]
async fn welcome_text_appears_on_the_home_page_as_escaped_paragraphs(db: PgPool) {
    let building = building(&db).await;
    building
        .save("demo", "", "Bienvenue <b>à tous</b>.\n\nAG le 3 juin.", "")
        .await;
    let home = get(&building.app, "demo", "/", None).await;
    assert!(!home.body.contains("<b>"), "HTML is escaped");
    assert!(
        home.body
            .contains("<p>Bienvenue &#60;b&#62;à tous&#60;/b&#62;.</p>"),
        "{}",
        home.body
    );
    assert!(home.body.contains("<p>AG le 3 juin.</p>"));
}

#[sqlx::test]
async fn home_page_links_the_cs_pages_for_the_cs_only(db: PgPool) {
    let building = building(&db).await;
    let cs_home = get(&building.app, "demo", "/", Some(&building.cs_cookie)).await;
    assert!(cs_home.body.contains("href=\"/settings\""));
    assert!(cs_home.body.contains("href=\"/lots\""));
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let owner_cookie = sign_in(&db, owner).await;
    let owner_home = get(&building.app, "demo", "/", Some(&owner_cookie)).await;
    assert!(!owner_home.body.contains("href=\"/settings\""));
}

#[sqlx::test]
async fn only_the_cs_reaches_the_settings(db: PgPool) {
    let building = building(&db).await;
    assert_eq!(
        get(
            &building.app,
            "demo",
            "/settings",
            Some(&building.cs_cookie)
        )
        .await
        .status,
        StatusCode::OK
    );
    let owner = support::owner(&db, building.community.id, "owner@example.test").await;
    let cookie = sign_in(&db, owner).await;
    assert_eq!(
        get(&building.app, "demo", "/settings", Some(&cookie))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let reply = post_form(
        &building.app,
        "demo",
        "/settings/identity",
        &cookie,
        &[
            ("name", "Pirate"),
            ("address", ""),
            ("welcome_text", ""),
            ("syndic_name", ""),
        ],
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(
        get(&building.app, "demo", "/settings", None).await.status,
        StatusCode::SEE_OTHER
    );
}
