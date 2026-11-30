//! A media manager writes an episode's NFO beside the file it has just
//! imported and notifies Rustyfin at the same moment (2026-11-30: The
//! Simpsons S38E09, NFO finished 0.08 s before the scan read it). A scan
//! that reads the NFO half-written, within the second it is finished in,
//! must not keep the half-read result: mtimes are to the second, so the
//! finished file looks unchanged.

use crate::common;
use rustyfin_data::repo::libraries;
use rustyfin_services::LibraryScanner;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use uuid::Uuid;

struct Tree(PathBuf);

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn set_mtime(path: &std::path::Path, when: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

/// The episode's name and etag.
async fn episode(app: &common::TestApp) -> (String, Option<String>) {
    sqlx::query_as("SELECT name, etag FROM media_items WHERE item_type = 'Episode'")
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
    let written = SystemTime::now() - Duration::from_millis(500);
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
    let first = scanner
        .scan(tv, std::slice::from_ref(&tv_root))
        .await
        .unwrap();
    let (_, racy) = episode(&app).await;

    // Finished in the same second.
    std::fs::write(
        &nfo,
        "<episodedetails><title>Homer the Finished</title><season>38</season>\
         <episode>9</episode></episodedetails>",
    )
    .unwrap();
    set_mtime(&nfo, written);

    // Once the files have settled, the next scan reads the episode again.
    tokio::time::sleep(Duration::from_millis(2600)).await;
    let second = scanner
        .scan(tv, std::slice::from_ref(&tv_root))
        .await
        .unwrap();
    let (name, settled) = episode(&app).await;
    assert_eq!(
        name, "Homer the Finished",
        "first scan {first:?} etag {racy:?}; second scan {second:?} etag {settled:?}"
    );
    app.cleanup().await;
}
