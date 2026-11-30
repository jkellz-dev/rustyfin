//! A media manager writes an episode's NFO beside the file it has just
//! imported and notifies Rustyfin at the same moment (2026-11-30: The
//! Simpsons S38E09, NFO written 0.08 s before the scan read it). A scan
//! that reads the NFO half-written, within the second it is finished in,
//! must not keep the half-read result: mtimes are to the second, so the
//! finished file looks unchanged.

use crate::common;
use rustyfin_data::repo::libraries;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use uuid::Uuid;

struct Tree(PathBuf);

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set_mtime(path: &std::path::Path, when: std::time::SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

async fn episode_name(app: &common::TestApp) -> String {
    sqlx::query_scalar("SELECT name FROM media_items WHERE item_type = 'Episode'")
        .fetch_one(&app.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_nfo_finished_in_the_second_it_was_read_is_read_again() {
    let app = common::TestApp::new().await;
    let tree = Tree(std::env::temp_dir().join(format!("rf-nfo-race-{}", Uuid::new_v4().simple())));
    let season = tree.0.join("tv/Show (2020)/Season 38");
    std::fs::create_dir_all(&season).unwrap();
    let video = season.join("Show (2020) - S38E09 - Jersey Score.mkv");
    let nfo = season.join("Show (2020) - S38E09 - Jersey Score.nfo");
    std::fs::write(&video, b"").unwrap();
    // Half-written: the manager is still writing it, a moment ago.
    std::fs::write(&nfo, "<episodedetails><season>38</season>").unwrap();
    let written = std::time::SystemTime::now() - std::time::Duration::from_millis(500);
    set_mtime(&nfo, written);

    let tv_root = tree.0.join("tv").to_string_lossy().to_string();
    let tv = libraries::create(
        &app.pool,
        "TV Shows",
        "tvshows",
        std::slice::from_ref(&tv_root),
    )
    .await
    .unwrap()
    .id;
    let scanner = LibraryScanner::new(app.data.clone(), None);
    scanner
        .scan(tv, std::slice::from_ref(&tv_root))
        .await
        .unwrap();

    // Finished in the same second.
    std::fs::write(
        &nfo,
        "<episodedetails><title>Homer the Finished</title><season>38</season>\
         <episode>9</episode></episodedetails>",
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&nfo)
        .unwrap()
        .set_modified(written)
        .unwrap();

    scanner
        .scan(tv, std::slice::from_ref(&tv_root))
        .await
        .unwrap();
    assert_eq!(episode_name(&app).await, "Homer the Finished");
    app.cleanup().await;
}
