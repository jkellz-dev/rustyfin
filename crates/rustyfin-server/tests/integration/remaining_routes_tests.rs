//! Routes the 2026-11-22 decision left to serve (rustyfin-oa9.1): storage,
//! library options, the subtitle playlist.
use crate::common;

use axum::http::StatusCode;

#[tokio::test]
async fn storage_names_each_librarys_folders_for_admins() {
    let app = common::TestApp::new().await;
    let (_, admin) = app.create_user("admin", true).await;
    let (_, viewer) = app.create_user("viewer", false).await;
    let dir = std::env::temp_dir();
    let lib = app.create_library("Movies", "movies").await;
    sqlx::query("UPDATE libraries SET paths = $2 WHERE id = $1")
        .bind(lib)
        .bind(vec![dir.display().to_string()])
        .execute(&app.pool)
        .await
        .unwrap();
    let (status, _) = app.get("/System/Info/Storage", &viewer).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app.get("/System/Info/Storage", &admin).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let folder = &body["Libraries"][0]["Folders"][0];
    assert_eq!(body["Libraries"][0]["Name"], "Movies", "{body}");
    assert_eq!(folder["Path"], dir.display().to_string(), "{body}");
    assert!(folder["FreeSpace"].as_u64().unwrap() > 0, "{body}");
    assert!(body["TranscodingTempFolder"]["Path"].is_string(), "{body}");
    app.cleanup().await;
}

#[tokio::test]
async fn library_options_list_only_the_nfo_reader() {
    let app = common::TestApp::new().await;
    let (_, token) = app.create_user("viewer", false).await;
    let (status, body) = app.get("/Libraries/AvailableOptions", &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["MetadataReaders"][0]["Name"], "Nfo", "{body}");
    assert_eq!(body["TypeOptions"], serde_json::json!([]), "{body}");
    app.cleanup().await;
}

#[tokio::test]
async fn a_subtitle_track_is_an_hls_playlist_of_its_webvtt() {
    let app = common::TestApp::new().await;
    let (_, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Movies", "movies").await;
    let film = app.create_media_item("Heat", "Movie", lib, None).await;
    sqlx::query("UPDATE media_items SET runtime_ticks = 600000000 WHERE id = $1")
        .bind(film)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type, codec, is_default) \
         VALUES ($1, 2, 'Subtitle', 'subrip', false)",
    )
    .bind(film)
    .execute(&app.pool)
    .await
    .unwrap();
    let id = film.simple();
    let (status, _, bytes) = app
        .get_bytes(
            &format!("/Videos/{id}/{id}/Subtitles/2/subtitles.m3u8?api_key=k%201"),
            &token,
        )
        .await;
    let body = String::from_utf8(bytes).unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.starts_with("#EXTM3U"), "{body}");
    assert!(
        body.contains("#EXTINF:60.000000,\nStream.vtt?api_key=k%201\n"),
        "{body}"
    );
    assert!(body.trim_end().ends_with("#EXT-X-ENDLIST"), "{body}");
    let (status, _, _) = app
        .get_bytes(
            &format!("/Videos/{id}/{id}/Subtitles/3/subtitles.m3u8"),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no such track");
    app.cleanup().await;
}
