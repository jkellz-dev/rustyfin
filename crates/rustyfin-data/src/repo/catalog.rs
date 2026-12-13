//! The change feed a linked Rustyfin syncs from (roadmap 16b.2r).
//!
//! Every item records the transaction that last changed it (`change_xid`,
//! set by triggers on the item, its streams and its images), and removals are
//! kept in `media_removals`. A cursor is a Postgres snapshot (`pg_snapshot`):
//! the changes since it are those it did not see. Unlike a sequence number,
//! that never misses a long transaction that commits after a later one.

use super::all;
use rustyfin_models::data::CatalogChange;
use sqlx::PgPool;
use uuid::Uuid;

/// The `Change` row as Postgres returns it; callers get it as [`CatalogChange`].
#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct CatalogChangeRecord {
    pub id: Uuid,
    pub item_type: String,
    pub library_id: Uuid,
    /// Its change, for paging (`xid,id`).
    pub change_xid: String,
}

/// Transitional name until callers move onto the data-layer traits.
pub use rustyfin_models::data::CatalogChange as Change;

impl From<CatalogChangeRecord> for CatalogChange {
    fn from(r: CatalogChangeRecord) -> Self {
        let CatalogChangeRecord {
            id,
            item_type,
            library_id,
            change_xid,
        } = r;
        CatalogChange {
            id,
            item_type,
            library_id,
            change_xid,
        }
    }
}

pub use rustyfin_models::data::CatalogPage as Page;

pub use rustyfin_models::data::{
    is_catalog_snapshot as is_snapshot, parse_catalog_after as parse_after,
};

/// Items changed since `since` (every item when `None`) in `libraries` (every
/// library when `None`), this server's own only, `limit` per page from
/// `after`. Removals since `since` come on the first page.
pub async fn changes(
    pool: &PgPool,
    libraries: Option<&[Uuid]>,
    since: Option<&str>,
    after: Option<&(String, Uuid)>,
    limit: i64,
) -> Result<Page, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // One snapshot for the cursor and what it read.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let snapshot: String = sqlx::query_scalar("SELECT pg_current_snapshot()::text")
        .fetch_one(&mut *tx)
        .await?;
    let mut changes: Vec<CatalogChangeRecord> = sqlx::query_as(
        "SELECT id, item_type, library_id, change_xid::text AS change_xid FROM media_items \
         WHERE link_id IS NULL AND library_id IS NOT NULL \
           AND ($1::uuid[] IS NULL OR library_id = ANY($1)) \
           AND ($2::text IS NULL OR (change_xid >= pg_snapshot_xmin($2::text::pg_snapshot) \
                AND NOT pg_visible_in_snapshot(change_xid, $2::text::pg_snapshot))) \
           AND ($3::text IS NULL OR (change_xid, id) > ($3::text::xid8, $4)) \
         ORDER BY change_xid, id LIMIT $5",
    )
    .bind(libraries)
    .bind(since)
    .bind(after.map(|a| a.0.as_str()))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await?;
    let next = if changes.len() as i64 > limit {
        changes.truncate(limit as usize);
        changes.last().map(|c| format!("{},{}", c.change_xid, c.id))
    } else {
        None
    };
    let removed: Vec<Uuid> = match (since, after) {
        (Some(since), None) => {
            sqlx::query_scalar(
                "SELECT DISTINCT r.item_id FROM media_removals r \
                 WHERE r.link_id IS NULL \
                   AND r.removed_xid >= pg_snapshot_xmin($2::text::pg_snapshot) \
                   AND NOT pg_visible_in_snapshot(r.removed_xid, $2::text::pg_snapshot) \
                   AND ($1::uuid[] IS NULL OR r.library_id = ANY($1)) \
                   AND NOT EXISTS (SELECT 1 FROM media_items m WHERE m.id = r.item_id)",
            )
            .bind(libraries)
            .bind(since)
            .fetch_all(&mut *tx)
            .await?
        }
        _ => Vec::new(),
    };
    tx.commit().await?;
    Ok(Page {
        changes: all(changes),
        removed,
        snapshot,
        next,
    })
}

/// Whether a reader of cursor `since` may have missed pruned removals of
/// `feed` (`media` or `people`): the newest one forgotten is not visible in
/// its snapshot. (Not "not before its `xmin`": `xmin` is the oldest running
/// transaction on the whole server, so any long one elsewhere would make
/// every fresh cursor look expired.)
pub async fn cursor_expired(pool: &PgPool, feed: &str, since: &str) -> Result<bool, sqlx::Error> {
    if !is_snapshot(since) {
        return Ok(true);
    }
    let expired: Option<bool> = sqlx::query_scalar(
        "SELECT NOT pg_visible_in_snapshot(pruned_xid, $2::text::pg_snapshot) \
         FROM change_feed_horizon WHERE feed = $1",
    )
    .bind(feed)
    .bind(since)
    .fetch_optional(pool)
    .await?;
    Ok(expired.unwrap_or(false))
}

/// Forget removals older than `days` days, and move each log's horizon to
/// the newest one forgotten. Returns (media, people) rows removed.
pub async fn prune_removals(pool: &PgPool, days: u32) -> Result<(u64, u64), sqlx::Error> {
    let mut counts = [0_u64; 2];
    for (i, (feed, table)) in [("media", "media_removals"), ("people", "people_removals")]
        .into_iter()
        .enumerate()
    {
        let mut tx = pool.begin().await?;
        // The table names are this function's own constants, never input.
        let gone: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE removed_at < now() - make_interval(days => $1) \
             RETURNING removed_xid::text"
        )))
        .bind(days as i32)
        .fetch_all(&mut *tx)
        .await?;
        if let Some(newest) = gone.iter().max_by_key(|x| x.parse::<u64>().unwrap_or(0)) {
            sqlx::query(
                "INSERT INTO change_feed_horizon (feed, pruned_xid) VALUES ($1, $2::text::xid8) \
                 ON CONFLICT (feed) DO UPDATE SET pruned_xid = CASE \
                     WHEN EXCLUDED.pruned_xid > change_feed_horizon.pruned_xid \
                     THEN EXCLUDED.pruned_xid ELSE change_feed_horizon.pruned_xid END",
            )
            .bind(feed)
            .bind(newest)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        counts[i] = gone.len() as u64;
    }
    Ok((counts[0], counts[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_are_checked_before_they_reach_postgres() {
        assert!(is_snapshot("100:105:"));
        assert!(is_snapshot("100:105:101,103"));
        assert!(!is_snapshot("nonsense"));
        assert!(!is_snapshot("100:105:1;DROP"));
        assert!(!is_snapshot(":1:"));
        let id = Uuid::nil();
        assert_eq!(parse_after(&format!("7,{id}")), Some(("7".into(), id)));
        assert_eq!(parse_after("x,1"), None);
        assert_eq!(parse_after("7"), None);
    }
}
