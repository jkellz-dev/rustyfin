//! Multi-disc albums keep their discs in folders inside the album ("CD 01",
//! "Disc 2"): one album, its tracks numbered by disc (2026-12-01, The
//! Smashing Pumpkins' "The Aeroplane Flies High", five CDs, showed as five
//! albums by an artist named after the album, and a whole scan found none
//! of its tracks).

use crate::common;
use rustyfin_data::repo::libraries;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use uuid::Uuid;

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("rf-discs-{}", Uuid::new_v4().simple()));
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

/// Each track's album, disc and number, in path order.
async fn tracks(app: &common::TestApp, library: Uuid) -> Vec<(String, Option<i32>)> {
    sqlx::query_as(
        "SELECT a.name, t.parent_index_number FROM media_items t \
         JOIN media_items a ON a.id = t.season_id \
         WHERE t.library_id = $1 AND t.item_type = 'Audio' ORDER BY t.path",
    )
    .bind(library)
    .fetch_all(&app.pool)
    .await
    .unwrap()
}

const ALBUM: &str = "music/Band/Big Box";

fn box_set(tree: &Tree) {
    tree.file(&format!("{ALBUM}/CD 01/01 - One.mp3"));
    tree.file(&format!("{ALBUM}/CD 01/02 - Two.mp3"));
    tree.file(&format!("{ALBUM}/CD 02/01 - Three.mp3"));
}

#[tokio::test]
async fn an_albums_disc_folders_are_one_album() {
    let tree = Tree::new();
    box_set(&tree);
    // Not a disc: the album's other folders hold no tracks of it.
    tree.file(&format!("{ALBUM}/Artwork/01 - Not A Track.mp3"));
    let app = common::TestApp::new().await;
    let music = libraries::create(&app.pool, "Music", "music", &[tree.path("music")])
        .await
        .unwrap()
        .id;
    LibraryScanner::new(app.data.clone(), None)
        .scan(music, &[tree.path("music")])
        .await
        .unwrap();

    assert_eq!(names(&app, music, "MusicArtist").await, ["Band"]);
    assert_eq!(names(&app, music, "MusicAlbum").await, ["Big Box"]);
    let on = |disc| ("Big Box".to_string(), Some(disc));
    assert_eq!(tracks(&app, music).await, [on(1), on(1), on(2)]);
    app.cleanup().await;
}

/// An album a notification's scan once split into one album per disc, under
/// an artist named after the album: a whole scan puts it back together.
#[tokio::test]
async fn a_whole_scan_mends_an_album_split_by_disc() {
    let tree = Tree::new();
    box_set(&tree);
    let app = common::TestApp::new().await;
    // What the old folder scan did: the artist's folder taken as the
    // library, so the album became an artist and each disc an album.
    let music = libraries::create(&app.pool, "Music", "music", &[tree.path("music/Band")])
        .await
        .unwrap()
        .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner
        .scan(music, &[tree.path("music/Band")])
        .await
        .unwrap();
    assert_eq!(names(&app, music, "MusicAlbum").await, ["CD 01", "CD 02"]);

    sqlx::query("UPDATE libraries SET paths = $2 WHERE id = $1")
        .bind(music)
        .bind(vec![tree.path("music")])
        .execute(&app.pool)
        .await
        .unwrap();
    scanner.scan(music, &[tree.path("music")]).await.unwrap();

    assert_eq!(names(&app, music, "MusicArtist").await, ["Band"]);
    assert_eq!(names(&app, music, "MusicAlbum").await, ["Big Box"]);
    let on = |disc| ("Big Box".to_string(), Some(disc));
    assert_eq!(tracks(&app, music).await, [on(1), on(1), on(2)]);
    app.cleanup().await;
}
