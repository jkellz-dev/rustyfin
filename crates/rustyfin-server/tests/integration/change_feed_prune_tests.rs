//! The change feed's removals are pruned after a while; a cursor older than
//! the newest pruned removal must start over (rustyfin-t88.3).
use crate::common;

use rustyfin_data::repo::catalog;

#[tokio::test]
async fn a_cursor_older_than_the_pruned_removals_starts_over() {
    let app = common::TestApp::new().await;
    let lib = app.create_library("Movies", "movies").await;
    let gone = app.create_media_item("Gone", "Movie", lib, None).await;
    let before = catalog::changes(&app.pool, None, None, None, 10)
        .await
        .unwrap()
        .snapshot;
    sqlx::query("DELETE FROM media_items WHERE id = $1")
        .bind(gone)
        .execute(&app.pool)
        .await
        .unwrap();
    assert!(
        !catalog::cursor_expired(&app.pool, "media", &before)
            .await
            .unwrap()
    );

    // Nothing old enough yet: nothing pruned, the cursor still good.
    assert_eq!(
        catalog::prune_removals(&app.pool, 30).await.unwrap(),
        (0, 0)
    );
    assert!(
        !catalog::cursor_expired(&app.pool, "media", &before)
            .await
            .unwrap()
    );

    sqlx::query("UPDATE media_removals SET removed_at = now() - interval '40 days'")
        .execute(&app.pool)
        .await
        .unwrap();
    let (media, _) = catalog::prune_removals(&app.pool, 30).await.unwrap();
    assert!(media >= 1, "{media}");
    assert!(
        catalog::cursor_expired(&app.pool, "media", &before)
            .await
            .unwrap(),
        "its removal is forgotten: start over"
    );
    let after = catalog::changes(&app.pool, None, None, None, 10)
        .await
        .unwrap()
        .snapshot;
    assert!(
        !catalog::cursor_expired(&app.pool, "media", &after)
            .await
            .unwrap()
    );
    assert!(
        !catalog::cursor_expired(&app.pool, "people", &before)
            .await
            .unwrap()
    );
    app.cleanup().await;
}

/// The feed at 250k items (roadmap 16b.2r): run by hand with
/// `cargo test -p rustyfin-server --test integration change_feed_at_250k -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn change_feed_at_250k() {
    let app = common::TestApp::new().await;
    let lib = app.create_library("Movies", "movies").await;
    let t = std::time::Instant::now();
    sqlx::query(
        "INSERT INTO media_items (item_type, library_id, name, sort_name, is_folder, path) \
         SELECT 'Movie', $1, 'Film ' || g, 'film ' || g, false, '/m/' || g || '.mkv' \
         FROM generate_series(1, 250000) g",
    )
    .bind(lib)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE media_items")
        .execute(&app.pool)
        .await
        .unwrap();
    println!("BENCH insert 250k: {:?}", t.elapsed());

    let full = |since: Option<String>| {
        let pool = app.pool.clone();
        async move {
            let t = std::time::Instant::now();
            let mut after = None;
            let mut n = 0;
            let mut first = None;
            let mut removed = 0;
            loop {
                let page = catalog::changes(&pool, None, since.as_deref(), after.as_ref(), 1000)
                    .await
                    .unwrap();
                first.get_or_insert(t.elapsed());
                n += page.changes.len();
                removed += page.removed.len();
                match page.next.as_deref().and_then(catalog::parse_after) {
                    Some(a) => after = Some(a),
                    None => return (n, removed, first.unwrap(), t.elapsed(), page.snapshot),
                }
            }
        }
    };
    let (n, _, first, all, cursor) = full(None).await;
    println!("BENCH full read: {n} items, first page {first:?}, all {all:?}");

    sqlx::query(
        "UPDATE media_items SET name = name || ' (changed)' \
         WHERE id IN (SELECT id FROM media_items WHERE library_id = $1 ORDER BY id LIMIT 100)",
    )
    .bind(lib)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "DELETE FROM media_items \
         WHERE id IN (SELECT id FROM media_items WHERE library_id = $1 ORDER BY id DESC LIMIT 100)",
    )
    .bind(lib)
    .execute(&app.pool)
    .await
    .unwrap();
    let (n, removed, first, all, _) = full(Some(cursor.clone())).await;
    println!(
        "BENCH since cursor: {n} changed, {removed} removed, first page {first:?}, all {all:?}"
    );
    let (n, removed, _, all, _) = full(Some(cursor)).await;
    println!("BENCH since cursor again: {n} changed, {removed} removed, {all:?}");
    let t = std::time::Instant::now();
    let pruned = catalog::prune_removals(&app.pool, 0).await.unwrap();
    println!("BENCH prune: {pruned:?} in {:?}", t.elapsed());
    assert_eq!(n, 100);
    app.cleanup().await;
}
