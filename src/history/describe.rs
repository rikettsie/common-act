//! One French sentence per history entry, from its kind and data. Events
//! store identifiers, never names: names are looked up when displayed.

use std::collections::HashMap;

use serde_json::Value;
use time::Date;
use time::macros::format_description;

/// Names of the memberships an entry refers to, by identifier.
pub(crate) type Names = HashMap<String, String>;

/// The membership identifiers `data` refers to.
pub(crate) fn referenced_memberships(data: &Value) -> impl Iterator<Item = &str> {
    [
        "membership_id",
        "owner_membership_id",
        "from_membership_id",
        "to_membership_id",
    ]
    .into_iter()
    .filter_map(|key| data.get(key).and_then(Value::as_str))
}

fn text<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_i64)
        .map_or_else(|| "?".to_owned(), |value| value.to_string())
}

/// « 12/06/2026 » from « 2026-06-12 ».
fn french_date(iso: &str) -> String {
    Date::parse(iso, format_description!("[year]-[month]-[day]")).map_or_else(
        |_| iso.to_owned(),
        |date| {
            format!(
                "{:02}/{:02}/{}",
                date.day(),
                u8::from(date.month()),
                date.year()
            )
        },
    )
}

fn quoted(value: &str) -> String {
    if value.is_empty() {
        "(vide)".to_owned()
    } else {
        format!("« {value} »")
    }
}

fn setting(data: &Value) -> String {
    let (label, show_values) = match text(data, "field") {
        "name" => ("Nom de la copropriété", true),
        "address" => ("Adresse", true),
        "syndic_name" => ("Nom du cabinet du Syndic", true),
        "syndic_address" => ("Adresse du siège du cabinet du Syndic", true),
        "welcome_text" => ("Texte d'accueil modifié", false),
        "data_controller" => ("Responsable du traitement des données désigné", false),
        "lots_visible" => ("Liste des lots visible des copropriétaires", true),
        _ => ("Réglage modifié", false),
    };
    if show_values {
        format!(
            "{label} : {} → {}",
            quoted(text(data, "old")),
            quoted(text(data, "new"))
        )
    } else {
        label.to_owned()
    }
}

/// The sentence for an entry of `kind`; `None` for a kind this version
/// does not know (a test checks every kind the database accepts has one).
pub(crate) fn describe(kind: &str, data: &Value, names: &Names) -> Option<String> {
    let name = |key: &str| {
        let id = text(data, key);
        names
            .get(id)
            .cloned()
            .unwrap_or_else(|| "une personne".to_owned())
    };
    let sentence = match kind {
        "created" => format!(
            "Copropriété ouverte (sous-domaine {})",
            text(data, "subdomain")
        ),
        "setting_changed" => setting(data),
        "suspended" => "Copropriété mise en pause par l'administrateur de la plateforme".to_owned(),
        "resumed" => {
            "Copropriété remise en service par l'administrateur de la plateforme".to_owned()
        }
        "member_return_requested" => format!(
            "Demande de retour après un refus, nouvelle invitation envoyée : {}",
            name("membership_id")
        ),
        "phone_numbers_changed" => format!("Téléphones modifiés : {}", name("membership_id")),
        "contact_changed" => {
            let card = text(data, "name");
            match text(data, "change") {
                "added" => format!("Contact ajouté au carnet : {card}"),
                "archived" => format!("Contact retiré du carnet : {card}"),
                "person_added" => format!("Personne ajoutée à la fiche {card}"),
                "person_edited" => format!("Personne modifiée sur la fiche {card}"),
                "person_removed" => format!("Personne retirée de la fiche {card}"),
                _ => format!("Fiche de contact modifiée : {card}"),
            }
        }
        "owner_details_changed" => {
            let fields: Vec<&str> = data
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|field| match field {
                    "email" => "adresse e-mail",
                    _ => "nom",
                })
                .collect();
            format!(
                "Coordonnées corrigées ({}) : {}",
                fields.join(", "),
                name("membership_id")
            )
        }
        "account_erased" => match text(data, "reason") {
            "no_lot_left" => "Compte effacé : plus aucun lot depuis trois mois".to_owned(),
            "platform_admin" => {
                "Compte effacé à la demande de la personne, par l'administrateur".to_owned()
            }
            _ => "Compte supprimé par la personne".to_owned(),
        },
        "syndic_changed" => match text(data, "action") {
            "contact_removed" => format!("Contact du Syndic retiré : {}", name("membership_id")),
            "contact_updated" => format!("Contact du Syndic modifié : {}", name("membership_id")),
            _ => format!("Contact du Syndic ajouté : {}", name("membership_id")),
        },
        "lot_added" => {
            let owner = if data
                .get("owner_membership_id")
                .and_then(Value::as_str)
                .is_some()
            {
                format!(", propriétaire : {}", name("owner_membership_id"))
            } else {
                ", sans propriétaire".to_owned()
            };
            format!(
                "Lot {} ajouté ({} tantièmes{owner})",
                text(data, "number"),
                number(data, "tantiemes")
            )
        }
        "lot_removed" => format!("Lot {} supprimé", text(data, "number")),
        "tantiemes_changed" => format!(
            "Tantièmes du lot {} : {} → {}",
            text(data, "number"),
            number(data, "old"),
            number(data, "new")
        ),
        "ownership_changed" => {
            let date = french_date(text(data, "date"));
            if data
                .get("from_membership_id")
                .and_then(Value::as_str)
                .is_some()
            {
                format!(
                    "Lot {} vendu le {date} : {} → {}",
                    text(data, "number"),
                    name("from_membership_id"),
                    name("to_membership_id")
                )
            } else {
                format!(
                    "Lot {} attribué à {} à compter du {date}",
                    text(data, "number"),
                    name("to_membership_id")
                )
            }
        }
        "member_invited" => format!("Invitation envoyée à {}", name("membership_id")),
        "member_joined" => format!("{} a rejoint l'espace", name("membership_id")),
        "member_declined" => format!("{} a refusé l'invitation", name("membership_id")),
        "member_removed" => format!("Retrait de {}", name("membership_id")),
        "co_member_added" => format!(
            "Invitation de {} comme co-membre du foyer de {}",
            name("membership_id"),
            name("owner_membership_id")
        ),
        "co_member_removed" => format!(
            "{} n'est plus co-membre du foyer de {}",
            name("membership_id"),
            name("owner_membership_id")
        ),
        "cs_mandate_started" => format!(
            "Mandat CS de {} (AG du {})",
            name("membership_id"),
            french_date(text(data, "ag_date"))
        ),
        "cs_mandate_ended" => format!(
            "Fin du mandat CS de {} le {}",
            name("membership_id"),
            french_date(text(data, "ended_on"))
        ),
        _ => return None,
    };
    Some(sentence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use sqlx::PgPool;

    #[sqlx::test]
    async fn every_kind_the_database_accepts_has_a_sentence(db: PgPool) {
        let definition: String = sqlx::query_scalar(
            "select pg_get_constraintdef(oid) from pg_constraint where conname = 'community_events_kind'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        let kinds: Vec<&str> = definition.split('\'').skip(1).step_by(2).collect();
        assert!(kinds.len() >= 15, "{kinds:?}");
        for kind in kinds {
            assert!(
                describe(kind, &json!({}), &Names::new()).is_some(),
                "no sentence for {kind}"
            );
        }
    }

    #[test]
    fn sentences_use_names_and_french_dates() {
        let names = Names::from([("m1".to_owned(), "Alice Martin".to_owned())]);
        assert_eq!(
            describe(
                "cs_mandate_ended",
                &json!({ "membership_id": "m1", "ended_on": "2026-12-20" }),
                &names
            )
            .unwrap(),
            "Fin du mandat CS de Alice Martin le 20/12/2026"
        );
        assert_eq!(
            describe(
                "tantiemes_changed",
                &json!({ "number": "12", "old": 420, "new": 410 }),
                &names
            )
            .unwrap(),
            "Tantièmes du lot 12 : 420 → 410"
        );
        assert_eq!(
            describe(
                "setting_changed",
                &json!({ "field": "address", "old": "", "new": "1 rue" }),
                &names
            )
            .unwrap(),
            "Adresse : (vide) → « 1 rue »"
        );
    }
}
