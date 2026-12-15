//! `rustyfin lyrics-watch`: lyrics for new albums, as they arrive.
//!
//! Every few minutes it reads the server's `rustyfin.toml` for the music
//! libraries set to `fetch_lyrics = true`, asks the server's database for
//! the albums stored there since it last looked, and fetches each one's
//! missing lyrics from LRCLIB ([`crate::lyrics::fill_missing`]). It writes
//! them beside the tracks, then tells the server, which reads them on the
//! rescan that follows. The server's media mount stays read-only.
//!
//! Where it got to is kept in a small file (`--state`). Without one (the
//! first run, or a pod whose home was emptied) it starts `--catch-up-hours`
//! back. Albums done already cost nothing: their tracks have lyrics, or
//! LRCLIB was asked within 30 days.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rustyfin_data::repo::{libraries, media_items};

use crate::prune::ServerFile;
use crate::scan::ScanOpts;

/// How many albums one look takes, at most; the rest wait for the next.
const BATCH: i64 = 50;

pub struct WatchOpts<'a> {
    pub server_config: &'a Path,
    pub state: &'a Path,
    pub interval: Duration,
    pub catch_up: chrono::Duration,
    /// Where to tell the server about written lyrics, and with which key.
    pub notify: Option<(&'a str, &'a str)>,
}

/// Look for new albums every `interval`, for ever.
pub async fn run(opts: &WatchOpts<'_>, scan: &ScanOpts<'_>) -> anyhow::Result<()> {
    tracing::info!(
        "Watching for new albums every {}s (state in {})",
        opts.interval.as_secs(),
        opts.state.display()
    );
    if opts.notify.is_none() {
        tracing::warn!(
            "No server to tell (server.url and server.api_key or api_key_file): \
             lyrics are written, and appear on the server's next scan"
        );
    }
    loop {
        if let Err(e) = look(opts, scan).await {
            tracing::warn!("Lyrics watch: {e:#}");
        }
        tokio::time::sleep(opts.interval).await;
    }
}

/// One look: the new albums' lyrics, then the cursor moved past them.
async fn look(opts: &WatchOpts<'_>, scan: &ScanOpts<'_>) -> anyhow::Result<()> {
    let file = ServerFile::load(opts.server_config)?;
    let wanted: Vec<&str> = file
        .libraries
        .iter()
        .filter(|l| l.fetch_lyrics && l.kind == "music")
        .map(|l| l.name.as_str())
        .collect();
    if wanted.is_empty() {
        tracing::debug!("No music library has fetch_lyrics = true");
        return Ok(());
    }
    let pool = rustyfin_data::pool::create_pool(&file.database.url()).await?;
    let mut ids = Vec::new();
    for name in wanted {
        match libraries::find_by_name(&pool, name).await? {
            Some(lib) => ids.push(lib.id),
            None => tracing::warn!("Library {name} is not in the database yet"),
        }
    }
    let mut since = read_cursor(opts.state).unwrap_or_else(|| Utc::now() - opts.catch_up);
    loop {
        let albums = media_items::albums_added_since(&pool, &ids, since, BATCH).await?;
        let Some((_, last)) = albums.last() else {
            break;
        };
        let last = *last;
        for (path, _) in &albums {
            album(Path::new(path), opts, scan).await;
        }
        since = last;
        write_cursor(opts.state, since)?;
        if albums.len() < usize::try_from(BATCH).unwrap_or(usize::MAX) {
            break;
        }
    }
    pool.close().await;
    Ok(())
}

/// One new album's lyrics; the server told when any were written.
async fn album(dir: &Path, opts: &WatchOpts<'_>, scan: &ScanOpts<'_>) {
    let stats = match crate::lyrics::fill_missing(dir, scan).await {
        Ok(stats) => stats,
        Err(e) => {
            tracing::warn!("Lyrics for {}: {e:#}", dir.display());
            return;
        }
    };
    tracing::info!(
        "Lyrics for {}: tracks={}, had={}, synced={}, upgraded={}, plain={}, instrumental={}, missing={}, recently_checked={}, unreadable={}, errors={}",
        dir.display(),
        stats.tracks,
        stats.had,
        stats.synced,
        stats.upgraded,
        stats.plain,
        stats.instrumental,
        stats.missing,
        stats.recently_checked,
        stats.unreadable,
        stats.errors,
    );
    if stats.synced + stats.upgraded + stats.plain > 0
        && !scan.dry_run
        && let Some((url, key)) = opts.notify
        && let Err(e) = crate::notify_server(url, key, &[dir]).await
    {
        tracing::warn!("Could not tell the server about {}: {e:#}", dir.display());
    }
}

fn read_cursor(state: &Path) -> Option<DateTime<Utc>> {
    let text = std::fs::read_to_string(state).ok()?;
    DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Written beside, then renamed over, so a crash never leaves half a cursor.
fn write_cursor(state: &Path, at: DateTime<Utc>) -> std::io::Result<()> {
    if let Some(dir) = state.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp: PathBuf = state.with_extension("tmp");
    std::fs::write(&tmp, at.to_rfc3339())?;
    std::fs::rename(&tmp, state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_survives_a_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("rustyfin-lyrics-watch-{}", std::process::id()));
        let state = dir.join("cursor");
        assert_eq!(read_cursor(&state), None);
        let at = DateTime::parse_from_rfc3339("2026-12-05T08:00:00.123456Z")
            .unwrap()
            .with_timezone(&Utc);
        write_cursor(&state, at).unwrap();
        assert_eq!(read_cursor(&state), Some(at));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_cursor_is_no_cursor() {
        let dir = std::env::temp_dir().join(format!("rustyfin-lyrics-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = dir.join("cursor");
        std::fs::write(&state, "yesterday").unwrap();
        assert_eq!(read_cursor(&state), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
