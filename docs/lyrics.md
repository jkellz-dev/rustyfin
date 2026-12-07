# Lyrics

Rustyfin serves a track's lyrics (`GET /Audio/{id}/Lyrics`, as Jellyfin does)
from, in order:

1. a file beside the track with the same name: `01 Song.lrc` or `01 Song.elrc`
   (synced, with timestamps), or `01 Song.txt` (plain);
2. lyrics embedded in the track's tags (ID3 `USLT`/`SYLT`, Vorbis `LYRICS`).

The scan records whether each track has lyrics (`HasLyrics`). A lyrics file
added later is noticed on the next scan.

## Fetching missing lyrics from LRCLIB

`rustyfin lyrics <music folder>` asks [LRCLIB](https://lrclib.net) for every
track that has no lyrics and writes what it finds beside the track: `.lrc`
when LRCLIB has synced lyrics, `.txt` when it has only plain ones. It never
touches a track that already has lyrics and never overwrites a file.

- A match is the same recording: LRCLIB is asked by artist, title, album and
  duration, all read from the track's tags. Tracks missing any of them are
  counted as `unreadable` and skipped.
- Instrumental tracks get no file.
- An album where LRCLIB lacked some tracks records `[lyrics] checked = <time>`
  in its folder's `.rustyfin.toml` and is not asked again for 30 days.
  `--force` asks again now; deleting the line does too.
- `--dry-run` prints what it would write.
- It ends with one line of counts:
  `Done: tracks=…, had=…, synced=…, plain=…, instrumental=…, missing=…,
  recently_checked=…, unreadable=…, errors=…`, and tells the server
  (`[server] url` and `api_key`) when it wrote anything.

## New albums, as they arrive

Set `fetch_lyrics = true` on a music library in `rustyfin.toml`:

```toml
[[library]]
name = "Music"
type = "music"
paths = ["/music"]
fetch_lyrics = true
```

and run `rustyfin lyrics-watch` beside the server, where the music is
writable. Every five minutes (`--interval`, in seconds) it reads
`rustyfin.toml` (`--server-config`, `/app/rustyfin.toml` by default) and the
server's database, takes the albums stored in those libraries since it last
looked, and fetches their missing lyrics as `rustyfin lyrics` does. When it
wrote any, it tells the server (`[server] url`, and `api_key` or
`api_key_file`), which reads them on the rescan that follows. Each album ends
with a line of the same counts as `Done:`.

- It keeps how far it got in `--state` (`.rustyfin/lyrics-watch` in its
  working folder). With none yet, it starts `--catch-up-hours` back (24).
- It only looks at new albums. Tracks added later to an album it has already
  seen, and the albums from before it started, are `rustyfin lyrics`'
  job.
- A linked server's albums are not on this disk, so it skips them.

Settings in `rustyfin-meta.toml`:

```toml
[lrclib]
url = "https://lrclib.net"   # or a self-hosted LRCLIB
rate_limit = 20              # requests per window
rate_window_secs = 10
```

LRCLIB is run by volunteers; keep the default pace for the public service. A
self-hosted copy (LRCLIB publishes its database dump) can go faster.

Run it where the music is writable; the server's own mount is read-only. Its settings come from `RUSTYFIN__LRCLIB__*`
in its environment, and its output ends with the `Done:` line. With Docker:

```sh
docker run --rm -v /path/to/music:/music ghcr.io/jkellz-dev/rustyfin-meta lyrics /music
```
