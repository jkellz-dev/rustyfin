//! A folder with no audio is not an album (owner, 2026-12-02): a mistagged
//! download left "Altin.Gun--Alem-TR-WEB-2021-OMA" beside the real album,
//! holding only an NFO and a cover, and it showed as an empty album.

use crate::common;
use rustyfin_data::repo::libraries;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use uuid::Uuid;

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rf-empty-album-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        Tree(root)
    }
    fn file(&self, rel: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"").unwrap();
    }
    fn path(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().to_string()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn albums(app: &common::TestApp, library: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT name FROM media_items WHERE library_id = $1 AND item_type = 'MusicAlbum' ORDER BY name",
    )
    .bind(library)
    .fetch_all(&app.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_folder_without_audio_is_no_album() {
    let tree = Tree::new();
    tree.file("music/Band/Real Album/01 - One.mp3");
    tree.file("music/Band/Band--Real-WEB-2021/album.nfo");
    tree.file("music/Band/Band--Real-WEB-2021/cover.jpg");
    let app = common::TestApp::new().await;
    let music = libraries::create(&app.pool, "Music", "music", &[tree.path("music")])
        .await
        .unwrap()
        .id;
    LibraryScanner::new(app.data.clone(), None)
        .scan(music, &[tree.path("music")])
        .await
        .unwrap();

    assert_eq!(albums(&app, music).await, ["Real Album"]);
    app.cleanup().await;
}

/// An album whose tracks have all gone (moved to the real album) leaves with
/// them, though its folder is still there.
#[tokio::test]
async fn an_album_whose_audio_has_gone_is_removed() {
    let tree = Tree::new();
    tree.file("music/Band/Real Album/01 - One.mp3");
    tree.file("music/Band/Band--Real-WEB-2021/01 - One.mp3");
    tree.file("music/Band/Band--Real-WEB-2021/album.nfo");
    let app = common::TestApp::new().await;
    let music = libraries::create(&app.pool, "Music", "music", &[tree.path("music")])
        .await
        .unwrap()
        .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner.scan(music, &[tree.path("music")]).await.unwrap();
    // The download is an album while it holds audio.
    assert_eq!(albums(&app, music).await.len(), 2);

    std::fs::remove_file(tree.0.join("music/Band/Band--Real-WEB-2021/01 - One.mp3")).unwrap();
    scanner.scan(music, &[tree.path("music")]).await.unwrap();

    assert_eq!(albums(&app, music).await, ["Real Album"]);
    app.cleanup().await;
}
