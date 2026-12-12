//! A friend's title matching more than one title here is never merged and is
//! listed for the admin (roadmap 16b.4, rustyfin-t88.8).
use crate::common;

use axum::http::StatusCode;
use rustyfin_data::repo::links;
use uuid::Uuid;

#[tokio::test]
async fn an_ambiguous_copy_stays_apart_and_is_listed() {
    let app = common::TestApp::new().await;
    let (_, admin) = app.create_user("admin", true).await;
    let (_, viewer) = app.create_user("viewer", false).await;
    let lib = app.create_library("Films", "movies").await;
    let link = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO links (id, name, kind, url) VALUES ($1, 'Alex', 'jellyfin', 'http://x')",
    )
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    let ids = |json: &str| serde_json::from_str::<serde_json::Value>(json).unwrap();
    let make = async |name: &str, ext: &str, linked: bool| {
        let id = app.create_media_item(name, "Movie", lib, None).await;
        sqlx::query(
            "UPDATE media_items SET external_ids = $2, path = $3, \
             link_id = CASE WHEN $4 THEN $5 ELSE NULL END, \
             remote_id = CASE WHEN $4 THEN id::text ELSE NULL END WHERE id = $1",
        )
        .bind(id)
        .bind(ids(ext))
        .bind((!linked).then(|| format!("/films/{name}.mkv")))
        .bind(linked)
        .bind(link)
        .execute(&app.pool)
        .await
        .unwrap();
        id
    };
    // Its TMDB id names one title here, its IMDb id another: torn.
    let one = make("Solaris", r#"{"Tmdb": "593"}"#, false).await;
    let two = make("Solaris (2002)", r#"{"Imdb": "tt0307479"}"#, false).await;
    let torn = make("Solaris", r#"{"Tmdb": "593", "Imdb": "tt0307479"}"#, true).await;
    // A clean match merges as before.
    let heat = make("Heat", r#"{"Tmdb": "949"}"#, false).await;
    let copy = make("Heat", r#"{"Tmdb": "949"}"#, true).await;

    links::merge(&app.pool).await.unwrap();
    let owner = |id: Uuid| {
        let pool = app.pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<Uuid>>("SELECT owner_id FROM media_items WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(owner(torn).await, None, "never merged");
    assert_eq!(owner(copy).await, Some(heat));

    let (status, _) = app.get("/api/v1/links/conflicts", &viewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = app.get("/api/v1/links/conflicts", &admin).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().unwrap_or_else(|| panic!("{list}"));
    assert_eq!(list.len(), 1, "{list:?}");
    let c = &list[0];
    assert_eq!(c["id"], torn.simple().to_string(), "{c}");
    assert_eq!(c["link"], "Alex", "{c}");
    assert_eq!(c["provider_ids"]["Imdb"], "tt0307479", "{c}");
    let mut matched: Vec<String> = c["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    matched.sort();
    let mut want = vec![one.simple().to_string(), two.simple().to_string()];
    want.sort();
    assert_eq!(matched, want, "{c}");
    assert!(
        c["matches"][0]["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/films/")),
        "{c}"
    );
    app.cleanup().await;
}
