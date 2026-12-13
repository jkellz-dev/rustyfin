//! A film's copies in different folders of one library are one title (owner,
//! 2026-12-12: the archive folder listed every film twice).
use crate::common;

use rustyfin_data::repo::{links, media_items};
use uuid::Uuid;

async fn film(app: &common::TestApp, lib: Uuid, path: &str, ids: &str, height: i32) -> Uuid {
    // Named by its folder: "Rare Exports (2010)" is "Rare Exports".
    let name = path
        .split('/')
        .nth(2)
        .unwrap_or(path)
        .trim_end_matches(" (2010)");
    let id = app.create_media_item(name, "Movie", lib, None).await;
    sqlx::query("UPDATE media_items SET path = $2, external_ids = $3, height = $4 WHERE id = $1")
        .bind(id)
        .bind(path)
        .bind(serde_json::from_str::<serde_json::Value>(ids).unwrap())
        .bind(height)
        .execute(&app.pool)
        .await
        .unwrap();
    id
}

async fn owner(app: &common::TestApp, id: Uuid) -> (Option<Uuid>, Option<String>) {
    sqlx::query_as("SELECT owner_id, extra_type FROM media_items WHERE id = $1")
        .bind(id)
        .fetch_one(&app.pool)
        .await
        .unwrap()
}

async fn played(app: &common::TestApp, user: Uuid, id: Uuid) -> Option<bool> {
    sqlx::query_scalar("SELECT played FROM user_data WHERE user_id = $1 AND item_id = $2")
        .bind(user)
        .bind(id)
        .fetch_optional(&app.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn copies_in_two_folders_are_one_title_that_outlives_either_file() {
    let app = common::TestApp::new().await;
    let (user, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Movies", "movies").await;
    let ids = r#"{"Tmdb": "48395", "Imdb": "tt1401143"}"#;
    let sd = film(
        &app,
        lib,
        "/movies/Rare Exports (2010)/Rare Exports [SDTV].m4v",
        ids,
        480,
    )
    .await;
    let hd = film(
        &app,
        lib,
        "/archive/Rare Exports (2010)/Rare Exports [Bluray-1080p].mkv",
        ids,
        1080,
    )
    .await;
    // Torn: its TMDB id is one film's, its IMDb id another's.
    let a = film(&app, lib, "/movies/A/a.mkv", r#"{"Tmdb": "1"}"#, 1080).await;
    let b = film(&app, lib, "/movies/B/b.mkv", r#"{"Imdb": "tt2"}"#, 1080).await;
    let torn = film(
        &app,
        lib,
        "/archive/AB/ab.mkv",
        r#"{"Tmdb": "1", "Imdb": "tt2"}"#,
        1080,
    )
    .await;
    // The SD copy was watched before the grouping.
    sqlx::query(
        "INSERT INTO user_data (user_id, item_id, played, play_count) VALUES ($1, $2, true, 1)",
    )
    .bind(user)
    .bind(sd)
    .execute(&app.pool)
    .await
    .unwrap();

    links::merge(&app.pool).await.unwrap();
    assert_eq!(
        owner(&app, sd).await,
        (Some(hd), Some("Version".into())),
        "the 1080p copy is the title"
    );
    assert_eq!(owner(&app, hd).await, (None, None));
    assert_eq!(
        played(&app, user, hd).await,
        Some(true),
        "watched carries over"
    );
    assert_eq!(played(&app, user, sd).await, None);
    for id in [a, b, torn] {
        assert_eq!(
            owner(&app, id).await,
            (None, None),
            "a torn match stays apart"
        );
    }
    let (_, list) = app
        .get(
            &format!(
                "/Items?ParentId={}&Recursive=true&IncludeItemTypes=Movie",
                lib.simple()
            ),
            &token,
        )
        .await;
    let names: Vec<&str> = list["Items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["Name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names.iter().filter(|n| **n == "Rare Exports").count(),
        1,
        "{names:?}"
    );

    // The SD copy's id was wrong after all: fixed, it is a title again,
    // unwatched; the watched state stays with the title.
    sqlx::query("UPDATE media_items SET external_ids = '{\"Tmdb\": \"999\"}' WHERE id = $1")
        .bind(sd)
        .execute(&app.pool)
        .await
        .unwrap();
    links::merge(&app.pool).await.unwrap();
    assert_eq!(owner(&app, sd).await, (None, None), "split off");
    assert_eq!(played(&app, user, sd).await, None);
    assert_eq!(played(&app, user, hd).await, Some(true));
    // Right again: grouped again.
    sqlx::query("UPDATE media_items SET external_ids = '{\"Tmdb\": \"48395\"}' WHERE id = $1")
        .bind(sd)
        .execute(&app.pool)
        .await
        .unwrap();
    links::merge(&app.pool).await.unwrap();
    assert_eq!(owner(&app, sd).await, (Some(hd), Some("Version".into())));

    // The archive copy is deleted: the SD one is the title again, still watched.
    media_items::delete_under_path(&app.pool, "/archive/Rare Exports (2010)")
        .await
        .unwrap();
    assert_eq!(owner(&app, sd).await, (None, None));
    assert_eq!(played(&app, user, sd).await, Some(true));
    app.cleanup().await;
}

/// A film upgraded under a new file name: the old item is deleted before the
/// new one is scanned, and the new one gets the users' watched state back
/// (owner, 2026-12-13: "park and restore"; rustyfin-ucd).
#[tokio::test]
async fn an_upgrade_under_a_new_name_keeps_the_watched_state() {
    let app = common::TestApp::new().await;
    let (user, _) = app.create_user("viewer", false).await;
    let lib = app.create_library("Movies", "movies").await;
    let ids = r#"{"Tmdb": "48395"}"#;
    let old = film(
        &app,
        lib,
        "/movies/Rare Exports (2010)/Rare Exports.m4v",
        ids,
        480,
    )
    .await;
    sqlx::query(
        "INSERT INTO user_data (user_id, item_id, played, play_count, is_favorite) \
         VALUES ($1, $2, true, 2, true)",
    )
    .bind(user)
    .bind(old)
    .execute(&app.pool)
    .await
    .unwrap();

    media_items::delete_by_path(&app.pool, "/movies/Rare Exports (2010)/Rare Exports.m4v")
        .await
        .unwrap();
    let new = film(
        &app,
        lib,
        "/movies/Rare Exports (2010)/Rare Exports.mkv",
        ids,
        1080,
    )
    .await;
    links::merge(&app.pool).await.unwrap();

    let (played, plays, favourite): (bool, i32, bool) = sqlx::query_as(
        "SELECT played, play_count, is_favorite FROM user_data WHERE user_id = $1 AND item_id = $2",
    )
    .bind(user)
    .bind(new)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert!(played && favourite && plays == 2);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM parked_user_data")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "given back, not kept twice");
    app.cleanup().await;
}

/// A collection made by hand with a film and another copy of it (put in by
/// hand, or grouped under it later) lists the film once (rustyfin-t88.9).
#[tokio::test]
async fn a_collection_lists_a_grouped_film_once() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("admin", true).await;
    let lib = app.create_library("Movies", "movies").await;
    let ids = r#"{"Tmdb": "48395"}"#;
    let sd = film(&app, lib, "/movies/Rare Exports (2010)/a.m4v", ids, 480).await;
    let hd = film(&app, lib, "/archive/Rare Exports (2010)/a.mkv", ids, 1080).await;
    let (status, made) = app
        .post(
            &format!("/Collections?Name=Xmas&Ids={},{}", sd.simple(), hd.simple()),
            &serde_json::json!({}),
            &token,
        )
        .await;
    assert!(status.is_success(), "{made}");
    let set = made["Id"].as_str().unwrap().to_string();
    links::merge(&app.pool).await.unwrap();

    let (_, list) = app.get(&format!("/Items?ParentId={set}"), &token).await;
    let got: Vec<&str> = list["Items"]
        .as_array()
        .unwrap_or_else(|| panic!("{list}"))
        .iter()
        .map(|i| i["Id"].as_str().unwrap())
        .collect();
    assert_eq!(got, vec![hd.simple().to_string()], "{list}");
    let (_, item) = app
        .get(&format!("/Users/{}/Items/{set}", uid.simple()), &token)
        .await;
    assert_eq!(item["ChildCount"], 1, "{item}");
    app.cleanup().await;
}
