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
    assert!(
        item["ImageBlurHashes"].get("Backdrop").is_none(),
        "unreadable: no blurhash: {item}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
    app.cleanup().await;
}
