#!/bin/sh
# Generates the synthetic media set the parity suite scans on both servers.
# A few seconds each, tiny, so every run starts from identical files.
# Usage: make_media.sh <output-dir>
set -eu

out="${1:?usage: make_media.sh <output-dir>}"
mkdir -p "$out/movies/Test Movie (2020)/featurettes" \
	"$out/shows/Test Show (2021)/Season 01" \
	"$out/music/Test Artist/Test Album (2019)" \
	"$out/music/Test Artist/Unboxed Album"

# Picard-style MusicBrainz tags (TXXX frames), so both servers read the same
# ids from the files: the ids Jellyfin's own online lookup found for this album.
MB_ALBUM=43bcfb95-f26c-4f8d-84f8-7b2ac5b8ab72
MB_GROUP=5b35fbbc-3f45-45a8-95a9-2545dbf44e7c
MB_ARTIST=7e84f845-ac16-41fe-9ff8-df12eb32af55

# Artwork, so the image fields (tags, blurhashes, aspect ratios) are recorded
# from real pictures: with none, Jellyfin answered without any and the suite
# never saw a cover's blurhash (owner, 2026-12-14, Finamp's warning). One
# frame of a test pattern per picture, each in its own colour and size.
picture() {
	ffmpeg -y -loglevel error -f lavfi -i "$2=size=$3" -frames:v 1 "$1"
}

# Fixed timestamps so the etag and DateCreated do not differ between runs.
video() {
	ffmpeg -y -loglevel error \
		-f lavfi -i "testsrc=duration=4:size=320x180:rate=24" \
		-f lavfi -i "sine=frequency=440:duration=4" \
		-c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -shortest \
		-metadata title="$2" "$1"
}
audio() {
	ffmpeg -y -loglevel error \
		-f lavfi -i "sine=frequency=$3:duration=4" \
		-c:a libmp3lame -b:a 64k \
		-metadata title="$2" -metadata artist="Test Artist" \
		-metadata album="Test Album" -metadata track="$4" -metadata genre="Test Music Genre" \
		-metadata "MusicBrainz Album Id=$MB_ALBUM" \
		-metadata "MusicBrainz Release Group Id=$MB_GROUP" \
		-metadata "MusicBrainz Artist Id=$MB_ARTIST" \
		-metadata "MusicBrainz Album Artist Id=$MB_ARTIST" "$1"
}
# A track carrying its cover inside the file (an album with no cover file).
audio_with_cover() {
	ffmpeg -y -loglevel error \
		-f lavfi -i "sine=frequency=$3:duration=4" -i "$5" \
		-map 0:a -map 1:v -c:a libmp3lame -b:a 64k -c:v mjpeg \
		-disposition:v attached_pic -id3v2_version 3 \
		-metadata:s:v title="Album cover" -metadata:s:v comment="Cover (front)" \
		-metadata title="$2" -metadata artist="Test Artist" \
		-metadata album="Unboxed Album" -metadata track="$4" -metadata genre="Unboxed Genre" "$1"
}

video "$out/movies/Test Movie (2020)/Test Movie (2020).mp4" "Test Movie"
# Extras (roadmap 11j): a trailer by suffix and a featurette by folder.
video "$out/movies/Test Movie (2020)/Test Movie (2020)-trailer.mp4" "Trailer"
video "$out/movies/Test Movie (2020)/featurettes/Making Of.mp4" "Making Of"
video "$out/shows/Test Show (2021)/Season 01/Test Show S01E01.mp4" "Pilot"
video "$out/shows/Test Show (2021)/Season 01/Test Show S01E02.mp4" "Second"
audio "$out/music/Test Artist/Test Album (2019)/01 First.mp3" "First" 330 1
audio "$out/music/Test Artist/Test Album (2019)/02 Second.mp3" "Second" 550 2

# Pictures beside the media, named as both servers read them.
picture "$out/movies/Test Movie (2020)/poster.jpg" "testsrc" 600x900
picture "$out/movies/Test Movie (2020)/fanart.jpg" "testsrc2" 1280x720
picture "$out/shows/Test Show (2021)/poster.jpg" "smptebars" 600x900
picture "$out/shows/Test Show (2021)/fanart.jpg" "rgbtestsrc" 1280x720
picture "$out/music/Test Artist/Test Album (2019)/cover.jpg" "mandelbrot" 500x500
picture "$out/music/Test Artist/folder.jpg" "yuvtestsrc" 500x500
# The unboxed album: its cover only inside the track, none beside it. Last
# in every list (older files, a name after "Test"), so the ids the cases
# capture (the first album, the first track) stay the Test Album's, which
# carries the MusicBrainz ids the cases assert. No year in its folder name:
# Jellyfin takes none from it and Rustyfin would, so the first year /Years
# lists would differ between the servers. A genre of its own (sorting after
# "Test Music Genre"), so the album's instant mix, made from its genre, holds
# only the Test Album's tracks: Jellyfin orders a mix at random, and with a
# track that has its own cover in it, its first item's shape changed by run.
tmp_cover="$(mktemp -d)/embedded.jpg"
picture "$tmp_cover" "pal75bars" 400x400
audio_with_cover "$out/music/Test Artist/Unboxed Album/01 Zulu.mp3" "Zulu" 660 1 "$tmp_cover"
rm -f "$tmp_cover"

# A Kodi-style NFO, so the film has a genre, a studio, an actor and a director:
# the routes by name (/Persons/{name}, /Genres/{name}, /Studios/{name}) need them.
cat >"$out/movies/Test Movie (2020)/Test Movie (2020).nfo" <<'EOF'
<?xml version="1.0" encoding="utf-8" standalone="yes"?>
<movie>
  <title>Test Movie</title>
  <year>2020</year>
  <genre>Test Genre</genre>
  <studio>Test Studio</studio>
  <director>Test Director</director>
  <actor>
    <name>Test Actor</name>
    <role>Lead</role>
    <type>Actor</type>
  </actor>
</movie>
EOF

# Lyrics (11a): Jellyfin reads <track>.lrc (synced) and <track>.txt (plain).
printf '[ar:Test Artist]\n[ti:First]\n[00:00.50]Line one\n[00:01.75]Line two\n\n[00:03.00][00:04.00]Twice\n' \
	>"$out/music/Test Artist/Test Album (2019)/01 First.lrc"
printf 'Plain one\n\nPlain two\n' >"$out/music/Test Artist/Test Album (2019)/02 Second.txt"

find "$out" -type f -exec touch -d "2021-01-01 00:00:00" {} +
find "$out/music/Test Artist/Unboxed Album" -type f -exec touch -d "2020-01-01 00:00:00" {} +
echo "media written to $out"
