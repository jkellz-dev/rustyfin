//! A notification names a show's (or an artist's) folder, and the scan of
//! that folder must treat it as that show, not as a library of shows: each
//! season folder became a show of its own ("Season 04", 2026-11-30), its
//! new episodes went under it, and full rescans left them there because the
//! files were unchanged. Those strays are repaired by the next whole scan.

use crate::common;
use rustyfin_data::repo::libraries;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use uuid::Uuid;

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rf-level-{}", Uuid::new_v4().simple()));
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

/// The names of the library's rows of `item_type`, sorted.
async fn names(app: &common::TestApp, library: Uuid, item_type: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT name FROM media_items WHERE library_id = $1 AND item_type = $2 ORDER BY name",
    )
    .bind(library)
    .bind(item_type)
    .fetch_all(&app.pool)
    .await
    .unwrap()
}

/// The show each episode is under, by episode file name.
async fn shows_of_episodes(app: &common::TestApp, library: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT s.name FROM media_items e JOIN media_items s ON s.id = e.series_id \
         WHERE e.library_id = $1 AND e.item_type = 'Episode' ORDER BY e.path",
    )
    .bind(library)
    .fetch_all(&app.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_shows_folder_is_scanned_as_that_show() {
    let tree = Tree::new();
    tree.file("tv/Show (2020)/Season 01/Show - S01E01.mkv");
    tree.file("tv/Other (2019)/Season 01/Other - S01E01.mkv");
    let app = common::TestApp::new().await;
    let tv = libraries::create(&app.pool, "TV Shows", "tvshows", &[tree.path("tv")])
        .await
        .unwrap()
        .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner.scan(tv, &[tree.path("tv")]).await.unwrap();

    // A new season arrives and the show's folder is scanned on its own.
    tree.file("tv/Show (2020)/Season 04/Show - S04E05.mkv");
    scanner
        .scan(tv, &[tree.path("tv/Show (2020)")])
        .await
        .unwrap();

    assert_eq!(names(&app, tv, "Series").await, ["Other", "Show"]);
    assert_eq!(
        shows_of_episodes(&app, tv).await,
        ["Other", "Show", "Show"],
        "every episode is under its show"
    );
    app.cleanup().await;
}

#[tokio::test]
async fn an_artists_folder_is_scanned_as_that_artist() {
    let tree = Tree::new();
    tree.file("music/Band/First Album (1991)/01 - One.mp3");
    let app = common::TestApp::new().await;
    let music = libraries::create(&app.pool, "Music", "music", &[tree.path("music")])
        .await
        .unwrap()
        .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner.scan(music, &[tree.path("music")]).await.unwrap();

    tree.file("music/Band/Live Album (2026)/01 - Live One.mp3");
    scanner
        .scan(music, &[tree.path("music/Band")])
        .await
        .unwrap();

    assert_eq!(names(&app, music, "MusicArtist").await, ["Band"]);
    assert_eq!(
        names(&app, music, "MusicAlbum").await,
        ["First Album", "Live Album"]
    );
    app.cleanup().await;
}

/// Shows a folder scan made of season folders before this was fixed: the
/// next whole scan moves their episodes back and removes them.
#[tokio::test]
async fn a_whole_scan_repairs_shows_made_of_season_folders() {
    let tree = Tree::new();
    tree.file("tv/Show (2020)/Season 01/Show - S01E01.mkv");
    tree.file("tv/Show (2020)/Season 04/Show - S04E05.mkv");
    let app = common::TestApp::new().await;
    // What the old folder scan did: the show's folder taken as the library,
    // so each season folder became a show.
    let tv = libraries::create(
        &app.pool,
        "TV Shows",
        "tvshows",
        &[tree.path("tv/Show (2020)")],
    )
    .await
    .unwrap()
    .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner
        .scan(tv, &[tree.path("tv/Show (2020)")])
        .await
        .unwrap();
    assert_eq!(names(&app, tv, "Series").await, ["Season 01", "Season 04"]);

    // The library as it really is, scanned whole.
    sqlx::query("UPDATE libraries SET paths = $2 WHERE id = $1")
        .bind(tv)
        .bind(vec![tree.path("tv")])
        .execute(&app.pool)
        .await
        .unwrap();
    scanner.scan(tv, &[tree.path("tv")]).await.unwrap();

    assert_eq!(names(&app, tv, "Series").await, ["Show"]);
    assert_eq!(shows_of_episodes(&app, tv).await, ["Show", "Show"]);
    assert_eq!(names(&app, tv, "Season").await, ["Season 1", "Season 4"]);
    app.cleanup().await;
}
