//! "More like this" lists each title once (owner, 2026-12-03, Plezy): a
//! friend's copy merged into a title here is a version of it, and was listed
//! beside it, without the watched mark the title has.
use crate::common;

use axum::http::StatusCode;
use uuid::Uuid;

async fn film(app: &common::TestApp, lib: Uuid, name: &str) -> Uuid {
    let id = app.create_media_item(name, "Movie", lib, None).await;
    sqlx::query("UPDATE media_items SET genres = ARRAY['Comedy'] WHERE id = $1")
        .bind(id)
        .execute(&app.pool)
        .await
        .unwrap();
    id
}

/// `copy` becomes a version of `title`, as a link merge leaves it.
async fn merge(app: &common::TestApp, copy: Uuid, title: Uuid) {
    sqlx::query("UPDATE media_items SET owner_id = $2 WHERE id = $1")
        .bind(copy)
        .bind(title)
        .execute(&app.pool)
        .await
        .unwrap();
}

fn names(body: &serde_json::Value) -> Vec<String> {
    let mut n: Vec<String> = body["Items"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .map(|i| i["Name"].as_str().unwrap().to_string())
        .collect();
    n.sort();
    n
}

#[tokio::test]
async fn a_merged_copy_is_not_listed_beside_its_title() {
    let app = common::TestApp::new().await;
    let (_, token) = app.create_user("viewer", true).await;
    let lib = app.create_library("Films", "movies").await;
    let seen = film(&app, lib, "Airplane!").await;
    let title = film(&app, lib, "Top Secret!").await;
    let copy = film(&app, lib, "Top Secret!").await;
    merge(&app, copy, title).await;

    let (status, body) = app.get(&format!("/Items/{seen}/Similar"), &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names(&body), ["Top Secret!"]);

    // Asked from the copy: neither it nor its title is like itself.
    let (_, body) = app.get(&format!("/Items/{copy}/Similar"), &token).await;
    assert_eq!(names(&body), ["Airplane!"]);
    app.cleanup().await;
}
