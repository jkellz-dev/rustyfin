//! The albums `rustyfin lyrics-watch` asks lyrics for: a library's own
//! albums stored after a time, oldest first, without a linked server's.
use crate::common;

use chrono::{Duration, Utc};
use rustyfin_data::repo::media_items;
use uuid::Uuid;

async fn album(app: &common::TestApp, lib: Uuid, name: &str, minutes_ago: i64) -> Uuid {
    let id = app.create_media_item(name, "MusicAlbum", lib, None).await;
    sqlx::query("UPDATE media_items SET path = $2, date_created = $3 WHERE id = $1")
        .bind(id)
        .bind(format!("/music/Band/{name}"))
        .bind(Utc::now() - Duration::minutes(minutes_ago))
        .execute(&app.pool)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn new_albums_are_listed_oldest_first() {
    let app = common::TestApp::new().await;
    let music = app.create_library("Music", "music").await;
    let other = app.create_library("Other Music", "music").await;
    album(&app, music, "Old", 120).await;
    album(&app, music, "Newer", 5).await;
    album(&app, music, "New", 10).await;
    album(&app, other, "Elsewhere", 5).await;
    let linked = album(&app, music, "Friend's", 5).await;
    sqlx::query(
        "INSERT INTO links (id, name, url, kind) VALUES ($1, 'friend', 'http://x', 'jellyfin')",
    )
    .bind(Uuid::new_v4())
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE media_items SET link_id = (SELECT id FROM links LIMIT 1) WHERE id = $1")
        .bind(linked)
        .execute(&app.pool)
        .await
        .unwrap();

    let since = Utc::now() - Duration::minutes(60);
    let found = media_items::albums_added_since(&app.pool, &[music], since, 10)
        .await
        .unwrap();
    let paths: Vec<&str> = found.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["/music/Band/New", "/music/Band/Newer"]);

    let limited = media_items::albums_added_since(&app.pool, &[music], since, 1)
        .await
        .unwrap();
    assert_eq!(limited.len(), 1);
    app.cleanup().await;
}
