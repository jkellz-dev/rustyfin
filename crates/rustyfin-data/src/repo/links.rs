//! Linked servers and the copies they share (roadmap 16b).
//!
//! A linked copy is a `media_items` row with `link_id` and `remote_id` and no
//! path. A copy of a film the server holds is a `Version` of it (`owner_id`),
//! so every list shows the film once and the copies are ranked like local
//! versions.

use super::all;
use rustyfin_models::data::{Link, LinkConflict};
use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::media_streams;

/// The `LinkRow` row as Postgres returns it; callers get it as [`Link`].
#[derive(Debug, Clone, sqlx::FromRow)]
pub(crate) struct LinkRecord {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub url: String,
    pub last_sync_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// Since when its server is down; `None` while it is up.
    pub offline_since: Option<DateTime<Utc>>,
}

/// Transitional name until callers move onto the data-layer traits.
pub use rustyfin_models::data::Link as LinkRow;

impl From<LinkRecord> for Link {
    fn from(r: LinkRecord) -> Self {
        let LinkRecord {
            id,
            name,
            kind,
            url,
            last_sync_at,
            last_error,
            offline_since,
        } = r;
        Link {
            id,
            name,
            kind,
            url,
            last_sync_at,
            last_error,
            offline_since,
        }
    }
}

/// The link of this name, made or brought up to date.
pub async fn upsert(pool: &PgPool, name: &str, kind: &str, url: &str) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO links (name, kind, url) VALUES ($1, $2, $3) \
         ON CONFLICT (name) DO UPDATE SET kind = EXCLUDED.kind, url = EXCLUDED.url \
         RETURNING id",
    )
    .bind(name)
    .bind(kind)
    .bind(url)
    .fetch_one(pool)
    .await
}

pub async fn list(pool: &PgPool) -> Result<Vec<LinkRow>, sqlx::Error> {
    sqlx::query_as::<_, LinkRecord>(
        "SELECT id, name, kind, url, last_sync_at, last_error, offline_since FROM links ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .map(all)
}

/// Per link: titles it brought that stand on their own (films and shows only
/// a friend has) and copies of films and episodes it holds.
pub async fn counts(pool: &PgPool) -> Result<HashMap<Uuid, (i64, i64)>, sqlx::Error> {
    let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT link_id, \
                COUNT(*) FILTER (WHERE owner_id IS NULL AND item_type IN ('Movie', 'Series')), \
                COUNT(*) FILTER (WHERE item_type IN ('Movie', 'Episode')) \
         FROM media_items WHERE link_id IS NOT NULL GROUP BY link_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(l, t, c)| (l, (t, c))).collect())
}

/// Friends' films and shows that [`merge`] leaves alone because their provider
/// ids (the same keys it matches on) name more than one title here, in their
/// library; with the titles they match, by name.
pub async fn conflicts(pool: &PgPool) -> Result<Vec<LinkConflict>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        copy_id: Uuid,
        link_name: String,
        item_type: String,
        name: String,
        production_year: Option<i32>,
        external_ids: Option<serde_json::Value>,
        match_id: Uuid,
        match_name: String,
        match_year: Option<i32>,
        match_path: Option<String>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "WITH keys(item_type, key) AS (VALUES \
             ('Movie', 'Tmdb'), ('Movie', 'Imdb'), \
             ('Series', 'Tvdb'), ('Series', 'Tmdb'), ('Series', 'Imdb')), \
         pairs AS ( \
             SELECT DISTINCT l.id AS l, o.id AS o FROM keys k \
             JOIN media_items l ON l.item_type = k.item_type \
              AND l.link_id IS NOT NULL AND l.owner_id IS NULL \
              AND l.external_ids->>k.key IS NOT NULL \
             JOIN media_items o ON o.external_ids->>k.key = l.external_ids->>k.key \
              AND o.library_id = l.library_id AND o.item_type = l.item_type \
              AND o.owner_id IS NULL AND o.link_id IS NULL), \
         torn AS (SELECT l FROM pairs GROUP BY l HAVING count(*) > 1) \
         SELECT c.id AS copy_id, k.name AS link_name, c.item_type, c.name, \
                c.production_year, c.external_ids, \
                o.id AS match_id, o.name AS match_name, o.production_year AS match_year, \
                o.path AS match_path \
         FROM torn t JOIN pairs p ON p.l = t.l \
         JOIN media_items c ON c.id = t.l JOIN links k ON k.id = c.link_id \
         JOIN media_items o ON o.id = p.o \
         ORDER BY c.name, c.id, o.name, o.id",
    )
    .fetch_all(pool)
    .await?;
    let mut out: Vec<LinkConflict> = Vec::new();
    for r in rows {
        let m = (r.match_id, r.match_name, r.match_year, r.match_path);
        match out.last_mut() {
            Some(last) if last.copy_id == r.copy_id => last.matches.push(m),
            _ => out.push(LinkConflict {
                copy_id: r.copy_id,
                link_name: r.link_name,
                item_type: r.item_type,
                name: r.name,
                production_year: r.production_year,
                external_ids: r.external_ids,
                matches: vec![m],
            }),
        }
    }
    Ok(out)
}

/// Remove every link whose name is not in `configured` (the config file's
/// `[[link]]` names, broken ones included): its copies, the libraries of its
/// own and everything in them, and the artwork local titles borrowed from
/// it. Local titles stay (with the details they borrowed). A title another
/// link holds is handed to that copy first, and what users had of the
/// link's own titles (watched, resume points, favourites) is kept aside and
/// given back when the title turns up again (owner, 2026-11-19: "Keep watched
/// history"). Returns (name, copies removed) per link.
pub async fn remove_unconfigured(
    pool: &PgPool,
    configured: &[String],
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let gone: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM links WHERE NOT (name = ANY($1)) ORDER BY name")
            .bind(configured)
            .fetch_all(pool)
            .await?;
    let mut removed = Vec::with_capacity(gone.len());
    for (id, name) in gone {
        let copies: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM media_items WHERE link_id = $1 AND item_type IN ('Movie', 'Episode')",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        // Treated as down first, so its titles move to another link's copy.
        set_offline(pool, id, true).await?;
        rehome(pool, id).await?;
        park_user_data(pool, id).await?;
        sqlx::query("DELETE FROM images WHERE path LIKE $1")
            .bind(format!("{LINK_SCHEME}{id}/%"))
            .execute(pool)
            .await?;
        // Copies and libraries of its own go with it (ON DELETE CASCADE).
        sqlx::query("DELETE FROM links WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;
        removed.push((name, copies));
    }
    // A title another link held is back under that copy: give its watched
    // state back now.
    if !removed.is_empty() {
        restore_parked(pool).await?;
    }
    Ok(removed)
}

/// Keep aside what users had of a link's titles (anything but an untouched
/// row), by provider ids, before its rows go.
async fn park_user_data(pool: &PgPool, link_id: Uuid) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "INSERT INTO parked_user_data (user_id, item_type, external_ids, season_number, \
             episode_number, name, playback_position_ticks, play_count, is_favorite, played, \
             rating, last_played_date, audio_stream_index, subtitle_stream_index) \
         SELECT ud.user_id, m.item_type, \
                COALESCE(CASE WHEN m.item_type = 'Episode' THEN s.external_ids ELSE m.external_ids END, '{}'), \
                m.parent_index_number, m.index_number, m.name, ud.playback_position_ticks, \
                ud.play_count, ud.is_favorite, ud.played, ud.rating, ud.last_played_date, \
                ud.audio_stream_index, ud.subtitle_stream_index \
         FROM user_data ud \
         JOIN media_items m ON m.id = ud.item_id \
         LEFT JOIN media_items s ON s.id = m.series_id \
         WHERE m.link_id = $1 AND m.item_type IN ('Movie', 'Series', 'Episode') \
           AND (ud.played OR ud.playback_position_ticks > 0 OR ud.is_favorite \
                OR ud.play_count > 0 OR ud.rating IS NOT NULL)",
    )
    .bind(link_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Keep aside what users had of this server's own films, shows and episodes
/// in `ids` (and the episodes under a show or season in it), by provider
/// ids, before the rows go: a film upgraded under a new file name is deleted
/// and comes back as a new item, and [`restore_parked`] (after every scan)
/// gives it back (owner, 2026-12-13: "park and restore"; rustyfin-ucd).
pub async fn park_deleted(pool: &PgPool, ids: &[Uuid]) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }
    let done = sqlx::query(
        "INSERT INTO parked_user_data (user_id, item_type, external_ids, season_number, \
             episode_number, name, playback_position_ticks, play_count, is_favorite, played, \
             rating, last_played_date, audio_stream_index, subtitle_stream_index) \
         SELECT ud.user_id, m.item_type, \
                COALESCE(CASE WHEN m.item_type = 'Episode' THEN s.external_ids ELSE m.external_ids END, '{}'), \
                m.parent_index_number, m.index_number, m.name, ud.playback_position_ticks, \
                ud.play_count, ud.is_favorite, ud.played, ud.rating, ud.last_played_date, \
                ud.audio_stream_index, ud.subtitle_stream_index \
         FROM user_data ud \
         JOIN media_items m ON m.id = ud.item_id \
         LEFT JOIN media_items s ON s.id = m.series_id \
         WHERE (m.id = ANY($1) OR m.series_id = ANY($1) OR m.season_id = ANY($1)) \
           AND m.link_id IS NULL AND m.item_type IN ('Movie', 'Series', 'Episode') \
           AND COALESCE(CASE WHEN m.item_type = 'Episode' THEN s.external_ids ELSE m.external_ids END, '{}') \
               ?| ARRAY['Tmdb', 'Imdb', 'Tvdb'] \
           AND (ud.played OR ud.playback_position_ticks > 0 OR ud.is_favorite \
                OR ud.play_count > 0 OR ud.rating IS NOT NULL)",
    )
    .bind(ids)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Give back kept-aside watched state to titles that turned up again: a film
/// or show with one of its provider ids, an episode by its series' ids and
/// its season and episode numbers. What a user has of the title now wins.
/// Returns how many rows were given back.
pub async fn restore_parked(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        r#"
        WITH found AS (
            SELECT DISTINCT ON (p.id) p.id AS parked, p.user_id, m.id AS item_id,
                   p.playback_position_ticks, p.play_count, p.is_favorite, p.played, p.rating,
                   p.last_played_date, p.audio_stream_index, p.subtitle_stream_index
            FROM parked_user_data p
            JOIN visible_media_items m
              ON m.item_type = p.item_type AND m.owner_id IS NULL
            LEFT JOIN media_items s ON s.id = m.series_id
            WHERE EXISTS (
                SELECT 1 FROM unnest(ARRAY['Tmdb', 'Imdb', 'Tvdb']) k
                WHERE p.external_ids->>k IS NOT NULL
                  AND (CASE WHEN p.item_type = 'Episode' THEN s.external_ids ELSE m.external_ids END)->>k
                      = p.external_ids->>k)
              AND (p.item_type <> 'Episode'
                   OR (m.parent_index_number = p.season_number AND m.index_number = p.episode_number))
            ORDER BY p.id, m.link_id NULLS FIRST, m.id
        ),
        given AS (
            INSERT INTO user_data (user_id, item_id, playback_position_ticks, play_count,
                                   is_favorite, played, rating, last_played_date,
                                   audio_stream_index, subtitle_stream_index)
            SELECT user_id, item_id, playback_position_ticks, play_count, is_favorite, played,
                   rating, last_played_date, audio_stream_index, subtitle_stream_index
            FROM found
            ON CONFLICT (user_id, item_id) DO NOTHING
        )
        DELETE FROM parked_user_data p USING found f WHERE p.id = f.parked
        "#,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Where a Rustyfin link's change feed was read up to; `None` before the
/// first sync that worked.
pub async fn catalog_cursor(pool: &PgPool, link_id: Uuid) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT catalog_cursor FROM links WHERE id = $1")
        .bind(link_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn set_catalog_cursor(
    pool: &PgPool,
    link_id: Uuid,
    cursor: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE links SET catalog_cursor = $2 WHERE id = $1")
        .bind(link_id)
        .bind(cursor)
        .execute(pool)
        .await?;
    Ok(())
}

/// Mark a link's server down (`offline`) or up. True when that changed.
pub async fn set_offline(pool: &PgPool, id: Uuid, offline: bool) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE links SET offline_since = CASE WHEN $2 THEN now() END \
         WHERE id = $1 AND (offline_since IS NOT NULL) <> $2",
    )
    .bind(id)
    .bind(offline)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Links whose server is down.
pub async fn offline_ids(pool: &PgPool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM links WHERE offline_since IS NOT NULL")
        .fetch_all(pool)
        .await
}

/// After a link went down: a title it stood for (its copy holding the
/// others as versions) is handed to a copy from a link that is up, so it
/// stays in the views. Its copies are let go and merged again, now
/// preferring links that are up.
pub async fn rehome(pool: &PgPool, link_id: Uuid) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "UPDATE media_items v SET owner_id = NULL, extra_type = NULL \
         FROM media_items r \
         WHERE v.owner_id = r.id AND v.extra_type = 'Version' AND v.link_id IS NOT NULL \
           AND r.link_id = $1 AND r.owner_id IS NULL AND r.item_type IN ('Movie', 'Series')",
    )
    .bind(link_id)
    .execute(pool)
    .await?;
    merge(pool).await
}

/// The libraries holding a link's copies, and any of its own.
pub async fn libraries_of(pool: &PgPool, link_id: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT library_id FROM media_items WHERE link_id = $1 AND library_id IS NOT NULL \
         UNION SELECT id FROM libraries WHERE link_id = $1",
    )
    .bind(link_id)
    .fetch_all(pool)
    .await
}

/// Record how a sync ended: `error` is None when it worked.
pub async fn record_sync(pool: &PgPool, id: Uuid, error: Option<&str>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE links SET last_error = $2, \
         last_sync_at = CASE WHEN $2::text IS NULL THEN now() ELSE last_sync_at END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

/// What is stored of a link's copies: remote id -> (row id, the friend's tag).
/// A film's first media source is stored under the film's id; any other
/// source (another version on the friend's server) as `<film>/<source>`
/// ([`remote_item`] gives the film's id back).
pub async fn stored_copies(
    pool: &PgPool,
    link_id: Uuid,
) -> Result<std::collections::HashMap<String, (Uuid, Option<String>)>, sqlx::Error> {
    let rows: Vec<(String, Uuid, Option<String>)> = sqlx::query_as(
        "SELECT remote_id, id, remote_etag FROM media_items WHERE link_id = $1 AND remote_id IS NOT NULL",
    )
    .bind(link_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(r, id, e)| (r, (id, e))).collect())
}

pub use rustyfin_models::data::remote_item;

/// The copy a link holds of the friend's item `remote` (its main copy when
/// the item has several versions), for the transcode relay's access check.
pub async fn find_copy(
    pool: &PgPool,
    link_id: Uuid,
    remote: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM media_items WHERE link_id = $1 \
         AND (remote_id = $2 OR remote_id LIKE $2 || '/%') \
         ORDER BY (remote_id LIKE '%/%'), id LIMIT 1",
    )
    .bind(link_id)
    .bind(remote)
    .fetch_optional(pool)
    .await
}

/// A friend's library with no local counterpart: the library of its own made
/// for it (no folders), found again by link and name on later syncs.
pub async fn ensure_library(
    pool: &PgPool,
    link_id: Uuid,
    name: &str,
    library_type: &str,
) -> Result<Uuid, sqlx::Error> {
    if let Some(id) =
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM libraries WHERE link_id = $1 AND name = $2")
            .bind(link_id)
            .bind(name)
            .fetch_optional(pool)
            .await?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "INSERT INTO libraries (name, library_type, paths, link_id) \
         VALUES ($1, $2, '{}', $3) RETURNING id",
    )
    .bind(name)
    .bind(library_type)
    .bind(link_id)
    .fetch_one(pool)
    .await
}

pub use rustyfin_models::data::LinkedItem;

pub use rustyfin_models::data::LinkCollection;

/// Make the link's stored collections `sets`; true when that changed them.
pub async fn set_collections(
    pool: &PgPool,
    link_id: Uuid,
    sets: &[LinkCollection],
) -> Result<bool, sqlx::Error> {
    let rows: Vec<(String, String, Option<String>, Vec<String>)> = sqlx::query_as(
        "SELECT remote_id, name, tmdb_id, members FROM link_collections WHERE link_id = $1",
    )
    .bind(link_id)
    .fetch_all(pool)
    .await?;
    let mut before: Vec<LinkCollection> = rows
        .into_iter()
        .map(|(remote_id, name, tmdb_id, mut members)| {
            members.sort();
            LinkCollection {
                remote_id,
                name,
                tmdb_id,
                members,
            }
        })
        .collect();
    let mut after: Vec<LinkCollection> = sets
        .iter()
        .cloned()
        .map(|mut s| {
            s.members.sort();
            s
        })
        .collect();
    before.sort();
    after.sort();
    after.dedup_by(|a, b| a.remote_id == b.remote_id);
    if before == after {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM link_collections WHERE link_id = $1")
        .bind(link_id)
        .execute(&mut *tx)
        .await?;
    for set in &after {
        sqlx::query(
            "INSERT INTO link_collections (link_id, remote_id, name, tmdb_id, members) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(link_id)
        .bind(&set.remote_id)
        .bind(&set.name)
        .bind(&set.tmdb_id)
        .bind(&set.members)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The films linked into `library_id` and the collections their servers put
/// them in: (the film, or the film it is a copy of; the collection's name,
/// empty when the friend has no collection of that id; its TMDB id).
pub async fn collection_members(
    pool: &PgPool,
    library_id: Uuid,
) -> Result<Vec<(Uuid, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        r#"
        WITH films AS (
            SELECT COALESCE(m.owner_id, m.id) AS film, m.link_id,
                   split_part(m.remote_id, '/', 1) AS remote_item,
                   NULLIF(m.external_ids->>'TmdbCollection', '') AS tmdb
            FROM media_items m
            WHERE m.library_id = $1 AND m.link_id IS NOT NULL AND m.item_type = 'Movie'
              AND (m.owner_id IS NULL OR m.extra_type = 'Version')
        )
        SELECT f.film, COALESCE(c.name, ''), f.tmdb
        FROM films f
        LEFT JOIN link_collections c ON c.link_id = f.link_id AND c.tmdb_id = f.tmdb
        WHERE f.tmdb IS NOT NULL
        UNION
        SELECT f.film, c.name, NULL
        FROM films f
        JOIN link_collections c ON c.link_id = f.link_id AND c.tmdb_id IS NULL
         AND f.remote_item = ANY(c.members)
        "#,
    )
    .bind(library_id)
    .fetch_all(pool)
    .await
}

/// The films libraries the link puts films in.
pub async fn movie_libraries(pool: &PgPool, link_id: Uuid) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT l.id FROM libraries l WHERE l.library_type = 'movies' AND (l.link_id = $1 \
         OR EXISTS (SELECT 1 FROM media_items m WHERE m.library_id = l.id AND m.link_id = $1))",
    )
    .bind(link_id)
    .fetch_all(pool)
    .await
}

/// Store a linked item (new or changed); returns its row id and whether it
/// was new. A new copy starts out on its own; [`merge`] makes it a version
/// and puts seasons and episodes in place.
pub async fn upsert_item(pool: &PgPool, film: &LinkedItem) -> Result<(Uuid, bool), sqlx::Error> {
    let (id, inserted): (Uuid, bool) = sqlx::query_as(
        r#"
        INSERT INTO media_items (
            item_type, library_id, name, sort_name, original_title, overview,
            community_rating, critic_rating, official_rating, genres, studios, tags,
            production_year, premiere_date, date_created, runtime_ticks,
            container, total_bitrate, width, height, size,
            external_ids, extra_data, is_folder, link_id, remote_id, remote_etag,
            index_number, parent_index_number
        ) VALUES (
            $25, $1, $2, $3, $4, $5,
            $6, $7, $8, $9, $10, $11,
            $12, $13, COALESCE($14, now()), $15,
            $16, $17, $18, $19, $20,
            $21, $22, $26, $23, $24, NULL,
            $27, $28
        )
        ON CONFLICT (link_id, remote_id) WHERE link_id IS NOT NULL DO UPDATE SET
            library_id = EXCLUDED.library_id, name = EXCLUDED.name,
            sort_name = EXCLUDED.sort_name, original_title = EXCLUDED.original_title,
            overview = EXCLUDED.overview, community_rating = EXCLUDED.community_rating,
            critic_rating = EXCLUDED.critic_rating, official_rating = EXCLUDED.official_rating,
            genres = EXCLUDED.genres, studios = EXCLUDED.studios, tags = EXCLUDED.tags,
            production_year = EXCLUDED.production_year, premiere_date = EXCLUDED.premiere_date,
            runtime_ticks = EXCLUDED.runtime_ticks, container = EXCLUDED.container,
            total_bitrate = EXCLUDED.total_bitrate, width = EXCLUDED.width,
            height = EXCLUDED.height, size = EXCLUDED.size,
            external_ids = EXCLUDED.external_ids, extra_data = EXCLUDED.extra_data,
            item_type = EXCLUDED.item_type, is_folder = EXCLUDED.is_folder,
            index_number = EXCLUDED.index_number,
            parent_index_number = EXCLUDED.parent_index_number,
            remote_etag = NULL, date_modified = now()
        RETURNING id, (xmax = 0)
        "#,
    )
    .bind(film.library_id)
    .bind(&film.name)
    .bind(&film.sort_name)
    .bind(&film.original_title)
    .bind(&film.overview)
    .bind(film.community_rating)
    .bind(film.critic_rating)
    .bind(&film.official_rating)
    .bind(&film.genres)
    .bind(&film.studios)
    .bind(&film.tags)
    .bind(film.production_year)
    .bind(film.premiere_date)
    .bind(film.date_created)
    .bind(film.runtime_ticks)
    .bind(&film.container)
    .bind(film.total_bitrate)
    .bind(film.width)
    .bind(film.height)
    .bind(film.size)
    .bind(&film.external_ids)
    .bind(&film.extra_data)
    .bind(film.link_id)
    .bind(&film.remote_id)
    .bind(&film.item_type)
    .bind(film.is_folder)
    .bind(film.index_number)
    .bind(film.parent_index_number)
    .fetch_one(pool)
    .await?;

    sqlx::query("DELETE FROM media_streams WHERE item_id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    for stream in &film.streams {
        let mut stream = stream.clone();
        stream.item_id = id;
        media_streams::insert(pool, &stream).await?;
    }
    sqlx::query("DELETE FROM images WHERE entity_id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    for (kind, index, tag) in &film.images {
        sqlx::query(
            "INSERT INTO images (entity_id, image_type, path, image_index) VALUES ($1, $2, $3, $4)",
        )
        .bind(id)
        .bind(kind)
        .bind(image_path(
            film.link_id,
            remote_item(&film.remote_id),
            kind,
            *index,
            tag,
        ))
        .bind(index)
        .execute(pool)
        .await?;
    }
    // Only now is the copy current: a sync cut short fetches it again.
    sqlx::query("UPDATE media_items SET remote_etag = $2 WHERE id = $1")
        .bind(id)
        .bind(&film.remote_etag)
        .execute(pool)
        .await?;
    Ok((id, inserted))
}

pub use rustyfin_models::data::{LINK_SCHEME, image_path, parse_image_path};

/// Remove the copies the friend no longer shares, and the artwork other
/// films borrowed from them (`remote_ids` are stored remote ids).
pub async fn delete_copies(
    pool: &PgPool,
    link_id: Uuid,
    remote_ids: &[String],
) -> Result<u64, sqlx::Error> {
    if remote_ids.is_empty() {
        return Ok(0);
    }
    let prefixes: Vec<String> = remote_ids
        .iter()
        .filter(|r| !r.contains('/'))
        .map(|r| format!("{LINK_SCHEME}{link_id}/{r}/%"))
        .collect();
    sqlx::query("DELETE FROM images WHERE path LIKE ANY($1)")
        .bind(&prefixes)
        .execute(pool)
        .await?;
    // A copy that held others (a film only friends have) hands them on at the
    // next merge; until then they go with it.
    let done = sqlx::query("DELETE FROM media_items WHERE link_id = $1 AND remote_id = ANY($2)")
        .bind(link_id)
        .bind(remote_ids)
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}

/// Make linked films and series that stand alone versions of the same title
/// elsewhere in their library, matched only by provider id (films: TMDB,
/// IMDb; series: TVDB, TMDB, IMDb):
/// - of a title this server holds, when exactly one matches;
/// - else of another linked copy of the same title, so two friends' copies
///   (or two versions on one friend's server) are one title too. The title's
///   main copy (a film's first source) is preferred, then the lowest id, so a
///   version dropped by the friend never takes the title with it.
///
/// Then seasons and episodes are put in place ([`place_shows`]), and a local
/// title that took in copies borrows what it lacks from them ([`borrow`]).
///
/// A copy whose provider ids match two of the server's titles stays alone:
/// a wrong merge would hide a title. Returns how many copies it merged.
pub async fn merge(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut merged = group_local_films(pool).await?;
    merged += group_local_shows(pool).await?;
    let offline = offline_ids(pool).await?;
    for (item_type, keys) in [
        ("Movie", &["Tmdb", "Imdb"][..]),
        ("Series", &["Tvdb", "Tmdb", "Imdb"][..]),
    ] {
        // One equality join per provider id, so Postgres hashes them: an
        // EXISTS over the keys compared every copy with every title of its
        // library, 2.9 s a sync (owner, 2026-11-23, pg_stat_statements).
        // The keys are this function's own constants, never input.
        let pairs = |others: &str| -> String {
            keys.iter()
                .map(|k| {
                    format!(
                        "SELECT l.id AS l, o.id AS o FROM media_items l \
                         JOIN media_items o ON o.external_ids->>'{k}' = l.external_ids->>'{k}' \
                          AND o.library_id = l.library_id AND o.item_type = $1 \
                          AND o.owner_id IS NULL AND {others} \
                         WHERE l.link_id IS NOT NULL AND l.owner_id IS NULL AND l.item_type = $1 \
                           AND l.external_ids->>'{k}' IS NOT NULL"
                    )
                })
                .collect::<Vec<_>>()
                .join(" UNION ")
        };
        let local: Vec<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "WITH pairs AS ({}) \
             SELECT l, (array_agg(o))[1] FROM pairs GROUP BY l HAVING count(DISTINCT o) = 1",
            pairs("o.link_id IS NULL")
        )))
        .bind(item_type)
        .fetch_all(pool)
        .await?;
        merged += make_versions(pool, &local).await?;

        // Each copy's first match among the linked copies (itself included):
        // the main copy of a server that is up, then the lowest id.
        let linked: Vec<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "WITH pairs AS ({}) \
             SELECT l, o FROM ( \
                 SELECT DISTINCT ON (p.l) p.l, p.o FROM pairs p \
                 JOIN media_items m ON m.id = p.o \
                 ORDER BY p.l, (m.link_id = ANY($2)), (m.remote_id LIKE '%/%'), m.id \
             ) first WHERE o <> l",
            pairs("o.link_id IS NOT NULL")
        )))
        .bind(item_type)
        .bind(&offline)
        .fetch_all(pool)
        .await?;
        merged += make_versions(pool, &linked).await?;
    }
    place_shows(pool).await?;
    borrow(pool).await?;
    restore_parked(pool).await?;
    Ok(merged)
}

/// Put the friends' seasons and episodes in place (after series are merged):
/// - a season goes under its series, or under the series that series merged
///   into; one with the same number there already (the server's own first,
///   else the friends' lowest id) makes it a `Version` of that one;
/// - an episode goes under its season (or the season that merged it), and is
///   a `Version` of an episode with the same number there.
///
/// Versions have no parent, so lists, counts and Next Up never see them; the
/// episode they belong to lists them as its copies. Returns how many rows
/// changed place.
pub async fn place_shows(pool: &PgPool) -> Result<u64, sqlx::Error> {
    // Copies from a link that is down go after the others.
    let offline: std::collections::HashSet<Uuid> = offline_ids(pool).await?.into_iter().collect();
    // Linked series: (link, remote id) -> the series it stands for, and names.
    let series: Vec<(Uuid, String, Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT link_id, remote_id, id, owner_id FROM media_items \
         WHERE link_id IS NOT NULL AND item_type = 'Series'",
    )
    .fetch_all(pool)
    .await?;
    let mut effective_series: HashMap<(Uuid, String), Uuid> = HashMap::new();
    for (link, remote, id, owner) in series {
        effective_series.insert((link, remote), owner.unwrap_or(id));
    }

    // Seasons.
    let seasons: Vec<LinkedSeasonRow> = sqlx::query_as(
        "SELECT id, link_id, remote_id, index_number, extra_data->>'RemoteSeriesId' \
         FROM media_items WHERE link_id IS NOT NULL AND item_type = 'Season'",
    )
    .fetch_all(pool)
    .await?;
    let series_ids: Vec<Uuid> = effective_series.values().copied().collect();
    let names = names_of(pool, &series_ids).await?;
    let local_seasons: Vec<(Uuid, Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT id, parent_id, index_number FROM media_items \
         WHERE item_type = 'Season' AND link_id IS NULL AND owner_id IS NULL \
           AND parent_id = ANY($1)",
    )
    .bind(&series_ids)
    .fetch_all(pool)
    .await?;
    let mut local_by_key: HashMap<(Uuid, i32), Uuid> = HashMap::new();
    for (id, parent, index) in local_seasons {
        if let Some(index) = index {
            local_by_key.entry((parent, index)).or_insert(id);
        }
    }
    let mut places: Vec<Place> = Vec::new();
    // (link, remote season) -> the season its episodes go under.
    let mut effective_season: HashMap<(Uuid, String), (Uuid, Uuid)> = HashMap::new();
    let mut groups: HashMap<(Uuid, i32), Vec<SeasonMember>> = HashMap::new();
    for (id, link, remote, index, remote_series) in seasons {
        let Some(series) = remote_series.and_then(|r| effective_series.get(&(link, r)).copied())
        else {
            continue;
        };
        match index {
            Some(index) => groups
                .entry((series, index))
                .or_default()
                .push((id, link, remote)),
            None => {
                places.push(Place::primary(id, series, None, names.get(&series)));
                effective_season.insert((link, remote), (id, series));
            }
        }
    }
    for ((series, index), mut members) in groups {
        members.sort_by_key(|m| (offline.contains(&m.1), m.0));
        let first = match local_by_key.get(&(series, index)) {
            Some(local) => *local,
            None => {
                let (id, _, _) = &members[0];
                places.push(Place::primary(*id, series, None, names.get(&series)));
                *id
            }
        };
        for (id, link, remote) in members {
            if id != first {
                places.push(Place::version(id, first));
            }
            effective_season.insert((link, remote), (first, series));
        }
    }

    // Episodes.
    let episodes: Vec<LinkedEpisodeRow> = sqlx::query_as(
        "SELECT id, link_id, remote_id, index_number, \
                    extra_data->>'RemoteSeasonId', extra_data->>'RemoteSeriesId' \
             FROM media_items WHERE link_id IS NOT NULL AND item_type = 'Episode'",
    )
    .fetch_all(pool)
    .await?;
    let season_ids: Vec<Uuid> = effective_season.values().map(|(s, _)| *s).collect();
    let season_names = names_of(pool, &season_ids).await?;
    let local_episodes: Vec<(Uuid, Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT id, parent_id, index_number FROM media_items \
         WHERE item_type = 'Episode' AND link_id IS NULL AND owner_id IS NULL \
           AND parent_id = ANY($1)",
    )
    .bind(&season_ids)
    .fetch_all(pool)
    .await?;
    let mut local_eps: HashMap<(Uuid, i32), Uuid> = HashMap::new();
    for (id, parent, index) in local_episodes {
        if let Some(index) = index {
            local_eps.entry((parent, index)).or_insert(id);
        }
    }
    let mut ep_groups: HashMap<(Uuid, i32), Vec<EpisodeMember>> = HashMap::new();
    for (id, link, remote, index, remote_season, remote_series) in episodes {
        let season = remote_season.and_then(|s| effective_season.get(&(link, s)).copied());
        match (season, index) {
            (Some((season, _)), Some(index)) => ep_groups
                .entry((season, index))
                .or_default()
                .push((offline.contains(&link), remote.contains('/'), id)),
            (Some((season, series)), None) => places.push(Place::episode(
                id,
                season,
                series,
                names.get(&series),
                season_names.get(&season),
            )),
            (None, _) => {
                // A season the friend does not share: under the series.
                if let Some(series) =
                    remote_series.and_then(|r| effective_series.get(&(link, r)).copied())
                {
                    places.push(Place::primary(id, series, None, names.get(&series)));
                }
            }
        }
    }
    let series_of_season: HashMap<Uuid, Uuid> = effective_season.values().copied().collect();
    for ((season, index), mut members) in ep_groups {
        // Up before down, a film's main copy before its other versions, then
        // the lowest id.
        members.sort();
        let series = series_of_season[&season];
        let first = match local_eps.get(&(season, index)) {
            Some(local) => *local,
            None => {
                let id = members[0].2;
                places.push(Place::episode(
                    id,
                    season,
                    series,
                    names.get(&series),
                    season_names.get(&season),
                ));
                id
            }
        };
        for (_, _, id) in members {
            if id != first {
                places.push(Place::version(id, first));
            }
        }
    }
    write_places(pool, &places).await
}

/// A linked season: id, link, remote id, number, the friend's series id.
type LinkedSeasonRow = (Uuid, Uuid, String, Option<i32>, Option<String>);
/// A linked episode in a (season, number) group, in the order the first is
/// picked: from a link that is down, another version of the friend's, id.
type EpisodeMember = (bool, bool, Uuid);
/// A linked season in a (series, number) group: id, link, remote id.
type SeasonMember = (Uuid, Uuid, String);
/// A linked episode: id, link, remote id, number, the friend's season and
/// series ids.
type LinkedEpisodeRow = (
    Uuid,
    Uuid,
    String,
    Option<i32>,
    Option<String>,
    Option<String>,
);

/// Where one linked row goes.
struct Place {
    id: Uuid,
    owner: Option<Uuid>,
    parent: Option<Uuid>,
    series: Option<Uuid>,
    season: Option<Uuid>,
    extra_type: Option<String>,
    series_name: Option<String>,
    season_name: Option<String>,
}

impl Place {
    fn primary(id: Uuid, parent: Uuid, season: Option<Uuid>, series_name: Option<&String>) -> Self {
        Place {
            id,
            owner: None,
            parent: Some(parent),
            series: Some(parent),
            season,
            extra_type: None,
            series_name: series_name.cloned(),
            season_name: None,
        }
    }

    fn episode(
        id: Uuid,
        season: Uuid,
        series: Uuid,
        series_name: Option<&String>,
        season_name: Option<&String>,
    ) -> Self {
        Place {
            id,
            owner: None,
            parent: Some(season),
            series: Some(series),
            season: Some(season),
            extra_type: None,
            series_name: series_name.cloned(),
            season_name: season_name.cloned(),
        }
    }

    fn version(id: Uuid, of: Uuid) -> Self {
        Place {
            id,
            owner: Some(of),
            parent: None,
            series: None,
            season: None,
            extra_type: Some("Version".into()),
            series_name: None,
            season_name: None,
        }
    }
}

async fn names_of(pool: &PgPool, ids: &[Uuid]) -> Result<HashMap<Uuid, String>, sqlx::Error> {
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, name FROM media_items WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

async fn write_places(pool: &PgPool, places: &[Place]) -> Result<u64, sqlx::Error> {
    if places.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = places.iter().map(|p| p.id).collect();
    let owners: Vec<Option<Uuid>> = places.iter().map(|p| p.owner).collect();
    let parents: Vec<Option<Uuid>> = places.iter().map(|p| p.parent).collect();
    let series: Vec<Option<Uuid>> = places.iter().map(|p| p.series).collect();
    let seasons: Vec<Option<Uuid>> = places.iter().map(|p| p.season).collect();
    let extra: Vec<Option<String>> = places.iter().map(|p| p.extra_type.clone()).collect();
    let series_names: Vec<Option<String>> = places.iter().map(|p| p.series_name.clone()).collect();
    let season_names: Vec<Option<String>> = places.iter().map(|p| p.season_name.clone()).collect();
    let done = sqlx::query(
        r#"
        UPDATE media_items m SET
            owner_id = u.owner, parent_id = u.parent, series_id = u.series,
            season_id = u.season, extra_type = u.extra,
            series_name = COALESCE(u.series_name, m.series_name),
            season_name = COALESCE(u.season_name, m.season_name)
        FROM unnest($1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[], $5::uuid[],
                    $6::text[], $7::text[], $8::text[])
             AS u(id, owner, parent, series, season, extra, series_name, season_name)
        WHERE m.id = u.id
          AND (m.owner_id IS DISTINCT FROM u.owner OR m.parent_id IS DISTINCT FROM u.parent
               OR m.series_id IS DISTINCT FROM u.series OR m.season_id IS DISTINCT FROM u.season
               OR m.extra_type IS DISTINCT FROM u.extra
               OR (u.series_name IS NOT NULL AND m.series_name IS DISTINCT FROM u.series_name)
               OR (u.season_name IS NOT NULL AND m.season_name IS DISTINCT FROM u.season_name))
        "#,
    )
    .bind(&ids)
    .bind(&owners)
    .bind(&parents)
    .bind(&series)
    .bind(&seasons)
    .bind(&extra)
    .bind(&series_names)
    .bind(&season_names)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// A local title with linked copies borrows what it lacks from one of them
/// (the first by id): artwork of each kind it has none of, overview, genres,
/// studios, ratings, premiere date, and provider ids it lacks. Its own values
/// always win. Borrowed artwork is a `link://` row like the copy's, removed
/// with the copy ([`delete_copies`]).
pub async fn borrow(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO images (entity_id, image_type, path, image_index)
        SELECT DISTINCT ON (v.owner_id, i.image_type, i.image_index)
               v.owner_id, i.image_type, i.path, i.image_index
        FROM media_items v
        JOIN media_items o ON o.id = v.owner_id AND o.link_id IS NULL
        JOIN images i ON i.entity_id = v.id
        WHERE v.link_id IS NOT NULL AND v.extra_type = 'Version'
          AND NOT EXISTS (SELECT 1 FROM images x
                          WHERE x.entity_id = v.owner_id AND x.image_type = i.image_type)
        ORDER BY v.owner_id, i.image_type, i.image_index, v.id
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        UPDATE media_items o SET
            overview = COALESCE(o.overview, v.overview),
            genres = COALESCE(NULLIF(o.genres, '{}'), v.genres),
            studios = COALESCE(NULLIF(o.studios, '{}'), v.studios),
            official_rating = COALESCE(o.official_rating, v.official_rating),
            community_rating = COALESCE(o.community_rating, v.community_rating),
            critic_rating = COALESCE(o.critic_rating, v.critic_rating),
            premiere_date = COALESCE(o.premiere_date, v.premiere_date),
            production_year = COALESCE(o.production_year, v.production_year),
            external_ids = COALESCE(v.external_ids, '{}'::jsonb) || COALESCE(o.external_ids, '{}'::jsonb)
        FROM (
            SELECT DISTINCT ON (owner_id) * FROM media_items
            WHERE link_id IS NOT NULL AND extra_type = 'Version' AND owner_id IS NOT NULL
            ORDER BY owner_id, id
        ) v
        WHERE o.id = v.owner_id AND o.link_id IS NULL
          AND (o.overview IS NULL OR o.genres IS NULL OR o.genres = '{}'
               OR o.official_rating IS NULL OR o.community_rating IS NULL
               OR o.premiere_date IS NULL OR o.production_year IS NULL
               OR NOT (COALESCE(o.external_ids, '{}'::jsonb) @> COALESCE(v.external_ids, '{}'::jsonb)))
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// This server's own copies of a film, in different folders of one library
/// (an archive folder beside the films folder), become versions of one
/// title: the best picture (then the biggest file) is the title, and what
/// users had of the others moves to it (owner, 2026-12-12: "group them").
/// Jellyfin keeps such files apart; Rustyfin does not. A group is made only
/// when every copy matches every other by TMDB or IMDb id and no title
/// outside it, so a torn match (TMDB naming one, IMDb another) stays apart.
/// Returns how many copies became versions.
pub async fn group_local_films(pool: &PgPool) -> Result<u64, sqlx::Error> {
    // A copy grouped from another folder whose ids no longer match its
    // title's (the wrong id was fixed) is a title again. What users had stays
    // with the title; the copy starts unwatched (owner, 2026-12-13). Versions
    // in the title's own folder are the scanner's, by file name: left alone.
    let split = sqlx::query(
        "UPDATE media_items v SET owner_id = NULL, extra_type = NULL \
         FROM media_items t \
         WHERE v.owner_id = t.id AND v.extra_type = 'Version' AND v.item_type = 'Movie' \
           AND v.link_id IS NULL AND t.link_id IS NULL \
           AND v.path IS NOT NULL AND t.path IS NOT NULL \
           AND regexp_replace(v.path, '/[^/]*$', '') <> regexp_replace(t.path, '/[^/]*$', '') \
           AND NOT (v.external_ids->>'Tmdb' IS NOT NULL \
                    AND v.external_ids->>'Tmdb' = t.external_ids->>'Tmdb') \
           AND NOT (v.external_ids->>'Imdb' IS NOT NULL \
                    AND v.external_ids->>'Imdb' = t.external_ids->>'Imdb')",
    )
    .execute(pool)
    .await?;
    if split.rows_affected() > 0 {
        tracing::info!(
            "{} copies no longer match their title's ids: titles of their own again",
            split.rows_affected()
        );
    }
    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT a.id, b.id FROM (VALUES ('Tmdb'), ('Imdb')) k(key) \
         JOIN media_items a ON a.item_type = 'Movie' AND a.owner_id IS NULL \
          AND a.link_id IS NULL AND a.external_ids->>k.key IS NOT NULL \
         JOIN media_items b ON b.external_ids->>k.key = a.external_ids->>k.key \
          AND b.library_id = a.library_id AND b.id <> a.id AND b.item_type = 'Movie' \
          AND b.owner_id IS NULL AND b.link_id IS NULL",
    )
    .fetch_all(pool)
    .await?;
    let groups = clean_groups(&pairs);
    if groups.is_empty() {
        return Ok(0);
    }
    let members: Vec<Uuid> = groups.iter().flatten().copied().collect();
    let ranks: HashMap<Uuid, (i32, i64)> = sqlx::query_as::<_, (Uuid, Option<i32>, Option<i64>)>(
        "SELECT id, height, size FROM media_items WHERE id = ANY($1)",
    )
    .bind(&members)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|(id, h, s)| (id, (h.unwrap_or(0), s.unwrap_or(0))))
    .collect();
    let mut to_main: Vec<(Uuid, Uuid)> = Vec::new();
    for group in groups {
        let Some(main) = group.iter().copied().max_by_key(|id| {
            (
                ranks.get(id).copied().unwrap_or_default(),
                std::cmp::Reverse(*id),
            )
        }) else {
            continue;
        };
        to_main.extend(group.into_iter().filter(|c| *c != main).map(|c| (c, main)));
    }
    move_user_data(pool, &to_main).await?;
    make_versions(pool, &to_main).await
}

/// This server's own copies of a show in different folders of one library
/// (`tv` and `tv_kids`) become one show, as films do ([`group_local_films`]):
/// the copy with the most episodes is the show, the others its versions, and
/// [`place_local_shows`] puts their seasons and episodes under it. A copy
/// whose ids no longer match is split off again first, its seasons and
/// episodes back in place (owner, 2026-12-13; rustyfin-1e1). Returns how
/// many shows became versions.
pub async fn group_local_shows(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let split: Vec<Uuid> = sqlx::query_scalar(
        "SELECT v.id FROM media_items v JOIN media_items t ON t.id = v.owner_id \
         WHERE v.item_type = 'Series' AND v.extra_type = 'Version' \
           AND v.link_id IS NULL AND t.link_id IS NULL \
           AND NOT EXISTS (SELECT 1 FROM unnest(ARRAY['Tvdb', 'Tmdb', 'Imdb']) k \
                WHERE v.external_ids->>k IS NOT NULL AND v.external_ids->>k = t.external_ids->>k)",
    )
    .fetch_all(pool)
    .await?;
    for v in &split {
        unplace_show(pool, *v).await?;
    }
    if !split.is_empty() {
        sqlx::query("UPDATE media_items SET owner_id = NULL, extra_type = NULL WHERE id = ANY($1)")
            .bind(&split)
            .execute(pool)
            .await?;
        tracing::info!(
            "{} shows no longer match their show's ids: shows of their own again",
            split.len()
        );
    }

    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT a.id, b.id FROM (VALUES ('Tvdb'), ('Tmdb'), ('Imdb')) k(key) \
         JOIN media_items a ON a.item_type = 'Series' AND a.owner_id IS NULL \
          AND a.link_id IS NULL AND a.external_ids->>k.key IS NOT NULL \
         JOIN media_items b ON b.external_ids->>k.key = a.external_ids->>k.key \
          AND b.library_id = a.library_id AND b.id <> a.id AND b.item_type = 'Series' \
          AND b.owner_id IS NULL AND b.link_id IS NULL",
    )
    .fetch_all(pool)
    .await?;
    let groups = clean_groups(&pairs);
    let mut grouped = 0;
    if !groups.is_empty() {
        let members: Vec<Uuid> = groups.iter().flatten().copied().collect();
        let episodes: HashMap<Uuid, i64> = sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT s.id, (SELECT count(*) FROM media_items e WHERE e.series_id = s.id \
                 AND e.item_type = 'Episode' AND e.owner_id IS NULL) \
             FROM media_items s WHERE s.id = ANY($1)",
        )
        .bind(&members)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
        let mut to_main: Vec<(Uuid, Uuid)> = Vec::new();
        for group in groups {
            let Some(main) = group.iter().copied().max_by_key(|id| {
                (
                    episodes.get(id).copied().unwrap_or_default(),
                    std::cmp::Reverse(*id),
                )
            }) else {
                continue;
            };
            to_main.extend(group.into_iter().filter(|c| *c != main).map(|c| (c, main)));
        }
        move_user_data(pool, &to_main).await?;
        grouped = make_versions(pool, &to_main).await?;
    }
    place_local_shows(pool).await?;
    Ok(grouped)
}

/// Put the seasons and episodes of this server's shows that are versions of
/// another of its shows under that show: one with the same number there
/// becomes a version of it (and what users had of it moves to it); any other
/// moves under it, remembering where it was (`extra_data` `LocalParent`,
/// `LocalSeason`, `LocalSeries`) so a scan leaves it there and a split puts
/// it back. Idempotent: run after every grouping and deletion.
pub async fn place_local_shows(pool: &PgPool) -> Result<(), sqlx::Error> {
    let shows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT v.id, v.owner_id FROM media_items v JOIN media_items t ON t.id = v.owner_id \
         WHERE v.item_type = 'Series' AND v.extra_type = 'Version' \
           AND v.link_id IS NULL AND t.link_id IS NULL AND t.owner_id IS NULL",
    )
    .fetch_all(pool)
    .await?;
    for (v, t) in shows {
        place_show(pool, v, t).await?;
    }
    Ok(())
}

async fn place_show(pool: &PgPool, v: Uuid, t: Uuid) -> Result<(), sqlx::Error> {
    // The show's seasons by number, its own before ones moved in.
    let seasons: Vec<(Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT id, index_number FROM media_items \
         WHERE parent_id = $1 AND item_type = 'Season' AND owner_id IS NULL \
         ORDER BY COALESCE(extra_data ? 'LocalParent', false), id",
    )
    .bind(t)
    .fetch_all(pool)
    .await?;
    let mut by_number: HashMap<i32, Uuid> = HashMap::new();
    for (id, n) in seasons {
        if let Some(n) = n {
            by_number.entry(n).or_insert(id);
        }
    }
    let own_seasons: Vec<(Uuid, Option<i32>)> = sqlx::query_as(
        "SELECT id, index_number FROM media_items WHERE parent_id = $1 AND item_type = 'Season' \
         AND owner_id IS NULL AND link_id IS NULL ORDER BY id",
    )
    .bind(v)
    .fetch_all(pool)
    .await?;
    for (s, n) in own_seasons {
        match n.and_then(|n| by_number.get(&n)).copied() {
            Some(title) => make_local_version(pool, s, title).await?,
            None => {
                move_under(pool, s, t, None, t).await?;
                if let Some(n) = n {
                    by_number.insert(n, s);
                }
            }
        }
    }

    // The show's episodes by (season, number), its own before moved ones;
    // a moved one that now has an own one beside it becomes its version.
    // (episode, its season, its number, the show it moved from).
    type Placed = (Uuid, Option<Uuid>, Option<i32>, Option<String>);
    let episodes: Vec<Placed> = sqlx::query_as(
        "SELECT id, parent_id, index_number, extra_data->>'LocalSeries' FROM media_items \
         WHERE series_id = $1 AND item_type = 'Episode' AND owner_id IS NULL AND link_id IS NULL \
         ORDER BY COALESCE(extra_data ? 'LocalSeries', false), id",
    )
    .bind(t)
    .fetch_all(pool)
    .await?;
    let v_text = v.to_string();
    let mut slot: HashMap<(Uuid, i32), (Uuid, bool)> = HashMap::new();
    let mut late: Vec<(Uuid, Uuid)> = Vec::new();
    for (id, parent, n, moved_from) in episodes {
        let (Some(p), Some(n)) = (parent, n) else {
            continue;
        };
        match slot.get(&(p, n)) {
            None => {
                slot.insert((p, n), (id, moved_from.is_none()));
            }
            Some(&(first, own)) => {
                if own && moved_from.as_deref() == Some(v_text.as_str()) {
                    late.push((id, first));
                }
            }
        }
    }
    for (id, first) in &late {
        make_local_version(pool, *id, *first).await?;
    }
    move_user_data(pool, &late).await?;

    let fresh: Vec<(Uuid, Option<i32>, Option<i32>)> = sqlx::query_as(
        "SELECT id, parent_index_number, index_number FROM media_items \
         WHERE series_id = $1 AND item_type = 'Episode' AND owner_id IS NULL AND link_id IS NULL \
         ORDER BY id",
    )
    .bind(v)
    .fetch_all(pool)
    .await?;
    for (e, season_number, n) in fresh {
        let Some(season) = season_number.and_then(|s| by_number.get(&s)).copied() else {
            continue;
        };
        match n.and_then(|n| slot.get(&(season, n))).map(|s| s.0) {
            Some(title) => {
                make_local_version(pool, e, title).await?;
                move_user_data(pool, &[(e, title)]).await?;
            }
            None => {
                move_under(pool, e, season, Some(season), t).await?;
                if let Some(n) = n {
                    slot.insert((season, n), (e, false));
                }
            }
        }
    }
    Ok(())
}

/// Make a season or episode a version of `title`, back in its own place first.
async fn make_local_version(pool: &PgPool, id: Uuid, title: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE media_items SET \
             parent_id = CASE WHEN extra_data ? 'LocalParent' THEN (extra_data->>'LocalParent')::uuid ELSE parent_id END, \
             season_id = CASE WHEN extra_data ? 'LocalParent' THEN (extra_data->>'LocalSeason')::uuid ELSE season_id END, \
             series_id = CASE WHEN extra_data ? 'LocalParent' THEN (extra_data->>'LocalSeries')::uuid ELSE series_id END, \
             extra_data = extra_data - 'LocalParent' - 'LocalSeason' - 'LocalSeries', \
             owner_id = $2, extra_type = 'Version' \
         WHERE id = $1",
    )
    .bind(id)
    .bind(title)
    .execute(pool)
    .await?;
    Ok(())
}

/// Move a season or episode under `parent` (season `season`, show `series`),
/// remembering where it was.
async fn move_under(
    pool: &PgPool,
    id: Uuid,
    parent: Uuid,
    season: Option<Uuid>,
    series: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE media_items SET \
             extra_data = COALESCE(extra_data, '{}'::jsonb) || jsonb_build_object( \
                 'LocalParent', parent_id, 'LocalSeason', season_id, 'LocalSeries', series_id), \
             parent_id = $2, season_id = COALESCE($3, season_id), series_id = $4 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(parent)
    .bind(season)
    .bind(series)
    .execute(pool)
    .await?;
    Ok(())
}

/// Put back what [`place_local_shows`] moved out of show `v`, and make what
/// it made versions (of its seasons and episodes, or of another copy's
/// placed in it) seasons and episodes of their own again. What users had
/// stays where it went.
pub async fn unplace_show(pool: &PgPool, v: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE media_items SET \
             parent_id = (extra_data->>'LocalParent')::uuid, \
             season_id = (extra_data->>'LocalSeason')::uuid, \
             series_id = (extra_data->>'LocalSeries')::uuid, \
             extra_data = extra_data - 'LocalParent' - 'LocalSeason' - 'LocalSeries' \
         WHERE link_id IS NULL AND extra_data ? 'LocalParent' \
           AND (extra_data->>'LocalSeries' = $1::text OR extra_data->>'LocalParent' = $1::text)",
    )
    .bind(v)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE media_items SET owner_id = NULL, extra_type = NULL \
         WHERE extra_type = 'Version' AND link_id IS NULL AND item_type IN ('Season', 'Episode') \
           AND (parent_id = $1 OR series_id = $1 OR owner_id IN ( \
                SELECT id FROM media_items WHERE (parent_id = $1 OR series_id = $1) \
                  AND item_type IN ('Season', 'Episode')))",
    )
    .bind(v)
    .execute(pool)
    .await?;
    Ok(())
}

/// Before rows in `gone` are deleted: shows grouped with a show in it (or
/// in it themselves) get their seasons and episodes back, and seasons and
/// episodes placed under a season in it go back too, so none cascade away
/// with rows they were only placed under.
pub async fn unplace_before_delete(pool: &PgPool, gone: &[Uuid]) -> Result<(), sqlx::Error> {
    let shows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM media_items WHERE item_type = 'Series' AND extra_type = 'Version' \
         AND link_id IS NULL AND (id = ANY($1) OR owner_id = ANY($1))",
    )
    .bind(gone)
    .fetch_all(pool)
    .await?;
    for v in shows {
        unplace_show(pool, v).await?;
    }
    sqlx::query(
        "UPDATE media_items SET \
             parent_id = (extra_data->>'LocalParent')::uuid, \
             season_id = (extra_data->>'LocalSeason')::uuid, \
             series_id = (extra_data->>'LocalSeries')::uuid, \
             extra_data = extra_data - 'LocalParent' - 'LocalSeason' - 'LocalSeries' \
         WHERE link_id IS NULL AND extra_data ? 'LocalParent' AND NOT (id = ANY($1)) \
           AND (parent_id = ANY($1) OR season_id = ANY($1) OR series_id = ANY($1))",
    )
    .bind(gone)
    .execute(pool)
    .await?;
    Ok(())
}

/// Groups of ids from match pairs: each connected set in which every id
/// matched every other (a set with a gap is a torn match, left alone).
fn clean_groups(pairs: &[(Uuid, Uuid)]) -> Vec<Vec<Uuid>> {
    let mut adj: HashMap<Uuid, std::collections::BTreeSet<Uuid>> = HashMap::new();
    for (a, b) in pairs {
        adj.entry(*a).or_default().insert(*b);
        adj.entry(*b).or_default().insert(*a);
    }
    let mut seen = std::collections::HashSet::new();
    let mut keys: Vec<Uuid> = adj.keys().copied().collect();
    keys.sort();
    let mut out = Vec::new();
    for start in keys {
        if !seen.insert(start) {
            continue;
        }
        let mut group = vec![start];
        let mut i = 0;
        while i < group.len() {
            for n in &adj[&group[i]] {
                if seen.insert(*n) {
                    group.push(*n);
                }
            }
            i += 1;
        }
        if group.iter().all(|id| adj[id].len() == group.len() - 1) {
            group.sort();
            out.push(group);
        }
    }
    out
}

/// (from, to): what each user had of `from` joins what they have of `to`
/// (watched if either was, plays added, the later position), and `from`'s
/// rows go.
pub async fn move_user_data(pool: &PgPool, pairs: &[(Uuid, Uuid)]) -> Result<(), sqlx::Error> {
    if pairs.is_empty() {
        return Ok(());
    }
    let from: Vec<Uuid> = pairs.iter().map(|p| p.0).collect();
    let to: Vec<Uuid> = pairs.iter().map(|p| p.1).collect();
    sqlx::query(
        "INSERT INTO user_data AS u (user_id, item_id, playback_position_ticks, play_count, \
             is_favorite, played, rating, last_played_date, audio_stream_index, subtitle_stream_index) \
         SELECT d.user_id, p.dst, d.playback_position_ticks, d.play_count, d.is_favorite, \
                d.played, d.rating, d.last_played_date, d.audio_stream_index, d.subtitle_stream_index \
         FROM unnest($1::uuid[], $2::uuid[]) AS p(src, dst) \
         JOIN user_data d ON d.item_id = p.src \
         ON CONFLICT (user_id, item_id) DO UPDATE SET \
             played = u.played OR EXCLUDED.played, \
             play_count = u.play_count + EXCLUDED.play_count, \
             is_favorite = u.is_favorite OR EXCLUDED.is_favorite, \
             rating = COALESCE(u.rating, EXCLUDED.rating), \
             playback_position_ticks = CASE \
                 WHEN EXCLUDED.last_played_date > COALESCE(u.last_played_date, '-infinity') \
                 THEN EXCLUDED.playback_position_ticks ELSE u.playback_position_ticks END, \
             last_played_date = GREATEST(u.last_played_date, EXCLUDED.last_played_date), \
             audio_stream_index = COALESCE(u.audio_stream_index, EXCLUDED.audio_stream_index), \
             subtitle_stream_index = COALESCE(u.subtitle_stream_index, EXCLUDED.subtitle_stream_index)",
    )
    .bind(&from)
    .bind(&to)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM user_data WHERE item_id = ANY($1)")
        .bind(&from)
        .execute(pool)
        .await?;
    Ok(())
}

/// (copy, film): the copy, and the copies it held, become versions of film.
async fn make_versions(pool: &PgPool, pairs: &[(Uuid, Uuid)]) -> Result<u64, sqlx::Error> {
    if pairs.is_empty() {
        return Ok(0);
    }
    let copies: Vec<Uuid> = pairs.iter().map(|p| p.0).collect();
    let films: Vec<Uuid> = pairs.iter().map(|p| p.1).collect();
    sqlx::query(
        "UPDATE media_items m SET owner_id = p.film \
         FROM unnest($1::uuid[], $2::uuid[]) AS p(copy, film) WHERE m.owner_id = p.copy",
    )
    .bind(&copies)
    .bind(&films)
    .execute(pool)
    .await?;
    let done = sqlx::query(
        "UPDATE media_items m SET owner_id = p.film, extra_type = 'Version' \
         FROM unnest($1::uuid[], $2::uuid[]) AS p(copy, film) WHERE m.id = p.copy",
    )
    .bind(&copies)
    .bind(&films)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_copies_that_all_match_each_other_are_grouped() {
        let id = |n: u128| Uuid::from_u128(n);
        // 1-2-3 all match: one group. 4-5 and 5-6 but not 4-6: torn, apart.
        let pairs = [
            (id(1), id(2)),
            (id(2), id(3)),
            (id(1), id(3)),
            (id(4), id(5)),
            (id(5), id(6)),
        ];
        assert_eq!(clean_groups(&pairs), vec![vec![id(1), id(2), id(3)]]);
    }

    #[test]
    fn a_copys_item_is_the_film_before_the_slash() {
        assert_eq!(remote_item("abc"), "abc");
        assert_eq!(remote_item("abc/def"), "abc");
    }

    #[test]
    fn image_paths_round_trip() {
        let link = Uuid::new_v4();
        let path = image_path(link, "abc123", "Backdrop", 2, "f00d");
        assert_eq!(
            parse_image_path(&path),
            Some((link, "abc123", "Backdrop", 2, "f00d"))
        );
        assert_eq!(parse_image_path("/srv/poster.jpg"), None);
    }
}
