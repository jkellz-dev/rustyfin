//! A film's provider id is read from its file or folder name
//! (`[tmdbid-48395]`), as Jellyfin does, beside the ids its NFO gives (the
//! NFO's win). Owner, 2026-12-11: films in the newly mounted archive had no
//! NFO, so no ids, and a friend's copy of each stayed a second card in
//! search and More Like This.
use crate::common;

use rustyfin_data::repo::links;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use uuid::Uuid;

struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("rustyfin-nameids-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).unwrap();
        Tree(root)
    }

    fn file(&self, rel: &str, body: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn scan(app: &common::TestApp, lib: Uuid, tree: &Tree) {
    LibraryScanner::new(app.data.clone(), None)
        .scan(lib, &[tree.0.to_string_lossy().to_string()])
        .await
        .expect("scan");
}

async fn ids_of(app: &common::TestApp, path_end: &str) -> (Uuid, serde_json::Value) {
    let (id, ids): (Uuid, Option<serde_json::Value>) =
        sqlx::query_as("SELECT id, external_ids FROM media_items WHERE path LIKE $1")
            .bind(format!("%{path_end}"))
            .fetch_one(&app.pool)
            .await
            .unwrap();
    (id, ids.unwrap_or_default())
}

#[tokio::test]
async fn a_film_without_an_nfo_takes_its_folders_id_and_its_friends_copy_merges() {
    let app = common::TestApp::new().await;
    let lib = app.create_library("Movies", "movies").await;
    let tree = Tree::new();
    tree.file(
        "Rare Exports (2010) [tmdbid-48395]/Rare Exports (2010) - [Bluray-1080p].mkv",
        "",
    );
    tree.file("Other (2001) [tmdbid-2]/Other (2001).mkv", "");
    tree.file(
        "Other (2001) [tmdbid-2]/Other (2001).nfo",
        "<movie><title>Other</title><uniqueid type=\"tmdb\">1</uniqueid></movie>",
    );
    scan(&app, lib, &tree).await;

    let (film, ids) = ids_of(&app, "[Bluray-1080p].mkv").await;
    assert_eq!(ids["Tmdb"], "48395", "{ids}");
    // The NFO's id wins over the folder's.
    let (_, other) = ids_of(&app, "Other (2001).mkv").await;
    assert_eq!(other["Tmdb"], "1", "{other}");

    // A friend's copy of the same film becomes a version of it.
    let link = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO links (id, name, kind, url) VALUES ($1, 'friend', 'jellyfin', 'http://x')",
    )
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    let copy = app
        .create_media_item("Rare Exports", "Movie", lib, None)
        .await;
    sqlx::query(
        "UPDATE media_items SET link_id = $2, remote_id = 'r1', \
         external_ids = '{\"Tmdb\": \"48395\"}' WHERE id = $1",
    )
    .bind(copy)
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    links::merge(&app.pool).await.unwrap();
    let (owner,): (Option<Uuid>,) =
        sqlx::query_as("SELECT owner_id FROM media_items WHERE id = $1")
            .bind(copy)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(owner, Some(film));
    app.cleanup().await;
}

#[tokio::test]
async fn a_film_scanned_before_gets_its_folders_id_on_the_next_scan() {
    let app = common::TestApp::new().await;
    let lib = app.create_library("Movies", "movies").await;
    let tree = Tree::new();
    tree.file("Film (2010) [tmdbid-77]/Film (2010).mkv", "");
    scan(&app, lib, &tree).await;
    // As an older build left it: stored, unchanged since, no ids.
    sqlx::query("UPDATE media_items SET external_ids = NULL WHERE item_type = 'Movie'")
        .execute(&app.pool)
        .await
        .unwrap();
    scan(&app, lib, &tree).await;
    let (_, ids) = ids_of(&app, "Film (2010).mkv").await;
    assert_eq!(ids["Tmdb"], "77", "{ids}");
    app.cleanup().await;
}

#[tokio::test]
async fn a_show_folder_gives_its_id_and_its_friends_copy_merges() {
    let app = common::TestApp::new().await;
    let lib = app.create_library("Shows", "tvshows").await;
    let tree = Tree::new();
    tree.file(
        "Mr. Robot (2015) [tvdbid-289590]/Season 01/Mr. Robot S01E01.mkv",
        "",
    );
    scan(&app, lib, &tree).await;
    let (show, ids): (Uuid, Option<serde_json::Value>) =
        sqlx::query_as("SELECT id, external_ids FROM media_items WHERE item_type = 'Series'")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    let ids = ids.unwrap_or_default();
    assert_eq!(ids["Tvdb"], "289590", "{ids}");

    let link = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO links (id, name, kind, url) VALUES ($1, 'friend', 'jellyfin', 'http://x')",
    )
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    let copy = app
        .create_media_item("Mr. Robot", "Series", lib, None)
        .await;
    sqlx::query(
        "UPDATE media_items SET link_id = $2, remote_id = 's1', \
         external_ids = '{\"Tvdb\": \"289590\"}' WHERE id = $1",
    )
    .bind(copy)
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    links::merge(&app.pool).await.unwrap();
    let (owner,): (Option<Uuid>,) =
        sqlx::query_as("SELECT owner_id FROM media_items WHERE id = $1")
            .bind(copy)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(owner, Some(show));
    app.cleanup().await;
}
