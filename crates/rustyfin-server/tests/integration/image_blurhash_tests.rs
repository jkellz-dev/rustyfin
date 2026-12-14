//! Image files get a real blurhash and size (rustyfin-c35): Finamp warned
//! the server was "not calculating blurhashes" (owner, 2026-12-13).
use crate::common;

#[tokio::test]
async fn a_cover_file_gets_a_blurhash_its_item_lists() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Music", "music").await;
    let album = app.create_media_item("Alem", "MusicAlbum", lib, None).await;
    let dir = std::env::temp_dir().join(format!("rf-cover-{}", album.simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let cover = dir.join("cover.png");
    // 120 by 120, a gradient.
    std::fs::write(&cover, include_bytes!("fixtures/cover.png")).unwrap();
    let broken = dir.join("broken.jpg");
    std::fs::write(&broken, b"not a picture").unwrap();
    for (kind, path) in [("Primary", &cover), ("Backdrop", &broken)] {
        sqlx::query(
            "INSERT INTO images (entity_id, image_type, path, image_index) VALUES ($1, $2, $3, 0)",
        )
        .bind(album)
        .bind(kind)
        .bind(path.display().to_string())
        .execute(&app.pool)
        .await
        .unwrap();
    }

    let read = rustyfin_services::library::image_details::fill(&app.data).await;
    assert_eq!(read, 2);
    assert_eq!(
        rustyfin_services::library::image_details::fill(&app.data).await,
        0,
        "not read again"
    );

    let (_, item) = app
        .get(
            &format!("/Users/{}/Items/{}", uid.simple(), album.simple()),
            &token,
        )
        .await;
    let tag = item["ImageTags"]["Primary"]
        .as_str()
        .unwrap_or_else(|| panic!("{item}"));
    let hash = item["ImageBlurHashes"]["Primary"][tag]
        .as_str()
        .unwrap_or_else(|| panic!("{item}"));
    assert_eq!(hash.len(), 28, "{item}");
    assert_eq!(item["PrimaryImageAspectRatio"], 1.0, "{item}");
    // Unreadable: a blurhash of its own all the same, never the cover's.
    let other = item["ImageBlurHashes"]["Backdrop"]
        .as_object()
        .and_then(|m| m.values().next())
        .unwrap_or_else(|| panic!("{item}"));
    assert_ne!(other.as_str(), Some(hash), "{item}");
    std::fs::remove_dir_all(&dir).unwrap();
    app.cleanup().await;
}

/// Finamp still warned after the pass (owner, 2026-12-14): a track showing
/// its album's cover named the cover's tag but listed no blurhash for it.
#[tokio::test]
async fn a_track_lists_its_albums_cover_and_blurhash() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Music", "music").await;
    let album = app.create_media_item("Alem", "MusicAlbum", lib, None).await;
    let track = app
        .create_media_item("Kara Toprak", "Audio", lib, Some(album))
        .await;
    // Never read (stored after the pass): still listed with a blurhash.
    sqlx::query(
        "INSERT INTO images (entity_id, image_type, path, image_index) VALUES ($1, 'Primary', '/m/alem/cover.jpg', 0)",
    )
    .bind(album)
    .execute(&app.pool)
    .await
    .unwrap();

    let (_, item) = app
        .get(
            &format!("/Users/{}/Items/{}", uid.simple(), track.simple()),
            &token,
        )
        .await;
    let tag = item["AlbumPrimaryImageTag"]
        .as_str()
        .unwrap_or_else(|| panic!("{item}"));
    assert!(
        item["ImageTags"].get("Primary").is_none(),
        "the album's cover, not its own: {item}"
    );
    let hash = item["ImageBlurHashes"]["Primary"][tag]
        .as_str()
        .unwrap_or_else(|| panic!("{item}"));
    assert!(hash.len() >= 6, "{item}");

    let (_, album_dto) = app
        .get(
            &format!("/Users/{}/Items/{}", uid.simple(), album.simple()),
            &token,
        )
        .await;
    assert_eq!(
        album_dto["ImageBlurHashes"]["Primary"][tag], hash,
        "{album_dto}"
    );
    app.cleanup().await;
}

/// Every image any list names carries a blurhash under its tag: Finamp
/// warned with nothing downloaded, from browsing alone (owner, 2026-12-14).
fn assert_every_image_has_a_blurhash(item: &serde_json::Value) {
    let hash = |kind: &str, tag: &str| {
        item["ImageBlurHashes"][kind][tag]
            .as_str()
            .unwrap_or_else(|| panic!("{kind} {tag} has no blurhash: {item}"))
            .to_string()
    };
    for (kind, tag) in item["ImageTags"].as_object().into_iter().flatten() {
        hash(kind, tag.as_str().unwrap());
    }
    for field in ["BackdropImageTags", "ParentBackdropImageTags"] {
        for tag in item[field].as_array().into_iter().flatten() {
            hash("Backdrop", tag.as_str().unwrap());
        }
    }
    for (field, kind) in [
        ("AlbumPrimaryImageTag", "Primary"),
        ("SeriesPrimaryImageTag", "Primary"),
        ("ParentLogoImageTag", "Logo"),
        ("ParentThumbImageTag", "Thumb"),
        ("ParentArtImageTag", "Art"),
    ] {
        if let Some(tag) = item[field].as_str() {
            hash(kind, tag);
        }
    }
}

#[tokio::test]
async fn every_list_finamp_reads_names_images_with_blurhashes() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", true).await;
    let music = app.create_library("Music", "music").await;
    let album = app
        .create_media_item("Alem", "MusicAlbum", music, None)
        .await;
    let track = app
        .create_media_item("Kara Toprak", "Audio", music, Some(album))
        .await;
    sqlx::query("UPDATE media_items SET genres = ARRAY['Psych'] WHERE id = ANY($1)")
        .bind(vec![album, track])
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO images (entity_id, image_type, path, image_index) VALUES ($1, 'Primary', '/m/alem/cover.jpg', 0)",
    )
    .bind(album)
    .execute(&app.pool)
    .await
    .unwrap();
    rustyfin_data::repo::libraries::mark_scanned(
        &app.pool,
        music,
        std::time::Duration::from_secs(1),
    )
    .await
    .unwrap();

    let u = uid.simple();
    let lib = music.simple();
    for path in [
        format!("/Users/{u}/Views"),
        format!("/Users/{u}/Items?ParentId={lib}&Recursive=true&IncludeItemTypes=MusicAlbum,Audio"),
        format!("/Users/{u}/Items/Latest?ParentId={lib}&IncludeItemTypes=Audio"),
        format!("/MusicGenres?ParentId={lib}"),
        format!("/Genres?ParentId={lib}"),
        format!("/Artists/AlbumArtists?ParentId={lib}"),
        format!("/Users/{u}/Items/{}", track.simple()),
    ] {
        let (status, body) = app.get(&path, &token).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{path}: {body}");
        let items: Vec<serde_json::Value> = match body.get("Items") {
            Some(list) => list.as_array().cloned().unwrap_or_default(),
            None => match body.as_array() {
                Some(list) => list.clone(),
                None => vec![body.clone()],
            },
        };
        for item in &items {
            assert_every_image_has_a_blurhash(item);
        }
    }
    let (_, genres) = app
        .get(&format!("/MusicGenres?ParentId={lib}"), &token)
        .await;
    assert!(
        genres["Items"][0]["ImageTags"]["Primary"].is_string(),
        "the album cover: {genres}"
    );
    app.cleanup().await;
}
