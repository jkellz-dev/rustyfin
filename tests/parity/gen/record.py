#!/usr/bin/env python3
"""Record Jellyfin's answers and write the Hurl case files that Rustyfin must match.

Jellyfin is the oracle. For each request in REQUESTS this asks the real Jellyfin
(through a pod inside the cluster namespace, because the namespace fence blocks the
caller from reaching sandbox pods) and writes a Hurl entry asserting what came back:
the status, the Content-Type, and the JSON *shape* (each key present and of the same
kind). Values that legitimately differ (ids, times, names, counts) are not asserted.

The generated files run unchanged against either server, so a case that fails on
Rustyfin is a parity gap. Run with -I (isolated mode):

    python3 -I tests/parity/gen/record.py            # all areas
    python3 -I tests/parity/gen/record.py system     # one area

Needs: kubectl, the `hurl-runner` and `jellyfin` pods in the `PARITY_NAMESPACE`
namespace (default `rustyfin-parity`), and a
bootstrapped Jellyfin (tests/parity/bootstrap/jellyfin.hurl).
"""
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

NS = os.environ.get("PARITY_NAMESPACE", "rustyfin-parity")
RUNNER = "hurl-runner"
JELLYFIN = "http://jellyfin:8096"
KUBECTL = os.environ.get("KUBECTL", "kubectl")
OUT = Path(__file__).resolve().parent.parent / "cases"

AUTH = 'MediaBrowser Token="{{token}}"'

# Deliberate differences from Jellyfin, each an owner decision. An assert matching
# `assert_re` in a request matching `path` and `query` (a subset of the request's
# query; None: no query at all) is written as a comment naming the reason instead of an assert, so the
# difference stays visible in the case file without failing the run.
KNOWN_DIFFERENCES = [
    # Finamp's requests (finamp area), under the same decisions as the
    # routes above: a track's date is its year, and audio has no Level.
    *[
        (path, query, r'\.PremiereDate" ', "tracks carry only ProductionYear, not a full release date (owner decision 2026-11-14)")
        for path, query in (
            ("/Users/{user_id}/Items", {"IncludeItemTypes": "Audio"}),
            ("/Users/{user_id}/Items", {"Ids": "{track_id}"}),
            ("/Users/{user_id}/Items/{track_id}", {}),
        )
    ],
    *[
        (
            path,
            {},
            r'MediaStreams\[0\]\.Level"',
            "audio has no level: Rustyfin leaves the key out rather than send a made-up 0 (stream_details_tests)",
        )
        for path in ("/Users/{user_id}/Items/{track_id}", "/Items/{track_id}/PlaybackInfo")
    ],
    (
        "/Users/{user_id}/Items/Latest",
        {},
        r'\$\[0\]\.(Container|RunTimeTicks|VideoType|ImageBlurHashes\.Backdrop)',
        "the synthetic titles share one date added, and the two servers break the tie differently (film first or show first)",
    ),
    (
        "/Items",
        {"IncludeItemTypes": "Audio"},
        r'\.PremiereDate" ',
        "tracks carry only ProductionYear, not a full release date (owner decision 2026-11-14)",
    ),
    (
        "/Plugins",
        {},
        r'\$\[0\]',
        "no plugins: a design boundary (roadmap.md); Jellyfin lists its bundled ones",
    ),
    (
        "/Items/{movie_id}/Images",
        {},
        r'\$\[0\]',
        "Jellyfin grabs a video frame as the poster of a film without art; Rustyfin does not extract images",
    ),
    (
        "/ScheduledTasks",
        {},
        r'LastExecutionResult\.|Triggers\[0\]\.IntervalTicks',
        "task history and schedules differ per server; the fields are there when a task has run",
    ),
    (
        "/Users/{user_id}/Items/Latest",
        None,
        r'\$\[0\]\.(Container|RunTimeTicks|VideoType|Artists|ArtistItems|AlbumArtist|ImageBlurHashes\.Backdrop)',
        "the synthetic titles share one date added, and the two servers break the tie differently (film first or show first)",
    ),
    (
        "/Genres",
        {},
        r'ImageTags\.Primary|ImageBlurHashes\.Primary',
        "Jellyfin makes a genre's picture from its titles' video frames; the test media have no art, and Rustyfin does not grab frames for genres",
    ),
    (
        "/MusicGenres",
        {},
        r'ImageTags\.Primary|ImageBlurHashes\.Primary',
        "Jellyfin makes a genre's picture from its titles' video frames; the test media have no art, and Rustyfin does not grab frames for genres",
    ),
    *[
        (
            path,
            {},
            r'\$\.Path"',
            "Jellyfin keeps a metadata folder per person, genre, studio and year; Rustyfin keeps none, so there is no path to give",
        )
        for path in (
            "/Persons/{person_name}",
            "/Genres/{genre_name}",
            "/Genres/{music_genre_name}",
            "/MusicGenres/{music_genre_name}",
            "/Studios/{studio_name}",
            "/Years/{year}",
        )
    ],
    (
        "/Items/{track_id}",
        {},
        r'\.PremiereDate" ',
        "tracks carry only ProductionYear, not a full release date (owner decision 2026-11-14)",
    ),
    (
        "/Items/Latest",
        {},
        r'\$\[0\]\.(Container|RunTimeTicks|VideoType|Artists|ArtistItems|AlbumArtist|ImageBlurHashes\.Backdrop)',
        "the synthetic titles share one date added, and the two servers break the tie differently (film first or show first)",
    ),
    *[
        (
            path,
            {},
            r'\$\.Path"',
            "Jellyfin's root folder is a folder in its config directory; Rustyfin's is virtual",
        )
        for path in ("/Items/Root", "/Users/{user_id}/Items/Root")
    ],
    (
        "/Items/{track_id}",
        {},
        r'MediaStreams\[0\]\.Level"',
        "audio has no level: Rustyfin leaves the key out rather than send a made-up 0 (stream_details_tests)",
    ),
    (
        "/Items/{track_id}/Images/Primary",
        {},
        r'^HTTP ',
        "a track without art shows its embedded cover or a placeholder (owner decision 2026-11-16); Jellyfin answers 404",
    ),
    (
        "/Genres/{genre_name}/Images/Primary",
        {},
        r'^HTTP ',
        "Jellyfin makes a genre's picture from its titles' video frames; the test media have no art, and Rustyfin does not grab frames for genres",
    ),
    (
        "/System/Configuration",
        {},
        r'PluginRepositories\[0\]',
        "no plugins (design rule): Rustyfin lists no plugin repository",
    ),
    (
        "/System/Logs",
        {},
        r'\$\[0\]',
        "Rustyfin logs to stdout (the container's log), not to log files",
    ),
    (
        "/Auth/PasswordResetProviders",
        {},
        r'\$\[0\]',
        "sign-in is forward auth: the server resets no passwords",
    ),
    (
        "/ScheduledTasks/{task_id}",
        {},
        r'Triggers\[0\]\.IntervalTicks',
        "Rustyfin schedules by cron; a daily scan is a DailyTrigger where Jellyfin's default is a 12-hour interval",
    ),
    *[
        (
            path,
            query,
            r'^HTTP ',
            "the server's folder browser is not served (owner decision 2026-11-22): libraries are set in Rustyfin's admin",
        )
        for path, query in (
            ("/Environment/Drives", {}),
            ("/Environment/DefaultDirectoryBrowser", {}),
            ("/Environment/ParentPath", {"path": "/media"}),
        )
    ],
    (
        "/Startup/User",
        {},
        r'^HTTP ',
        "no setup wizard: users come from forward auth (owner decision 2026-11-22)",
    ),
    (
        "/Audio/{track_id}/RemoteSearch/Lyrics",
        {},
        r'^HTTP ',
        "the metadata editor's remote searches are not served (owner decision 2026-11-22): rustyfin-meta fetches",
    ),
    (
        "/Sessions",
        {},
        r'RemoteEndPoint',
        "behind forward auth the client's address is the proxy's, so Rustyfin leaves it out",
    ),
    (
        "/System/ActivityLog/Entries",
        {},
        r'Items\[0\]\.(ShortOverview|ItemId)"',
        "the first entry is whatever each server did last (Jellyfin: a sign-in, with its address; Rustyfin: a library change), and those keys are per entry",
    ),
    (
        "/Genres/{genre_name}",
        {},
        r'ImageTags\.Primary|ImageBlurHashes\.Primary|PrimaryImageAspectRatio',
        "Jellyfin makes a genre's picture from its titles' video frames; the test media have no art, and Rustyfin does not grab frames for genres",
    ),
    (
        "/MusicGenres/{music_genre_name}",
        {},
        r'ImageTags\.Primary|ImageBlurHashes\.Primary|PrimaryImageAspectRatio',
        "Jellyfin makes a music genre's picture from its titles' art; Rustyfin makes no pictures for genres",
    ),
    *[
        (
            path,
            query,
            r'\.PremiereDate" ',
            "tracks carry only ProductionYear, not a full release date (owner decision 2026-11-14)",
        )
        for path, query in (
            ("/Songs/{track_id}/InstantMix", {}),
            ("/Albums/{album_id}/InstantMix", {}),
            ("/Artists/{artist_id}/InstantMix", {}),
            ("/Items/{track_id}/InstantMix", {}),
            ("/Artists/InstantMix", {}),
            ("/MusicGenres/{music_genre_name}/InstantMix", {}),
            ("/MusicGenres/InstantMix", {}),
        )
    ],
    (
        "/Items",
        {"Years": "{year}"},
        r'Items\[0\]\.(AirDays|Container|VideoType|ImageBlurHashes\.Backdrop)"',
        "the year asked is each server's first listed: Jellyfin's is 2020 (a film; its test album has no year), Rustyfin's is 2019 (the album, from its folder name), and an album has no AirDays, container, video type or backdrop",
    ),
    *[
        (
            path,
            {},
            r'^HTTP ',
            "metadata is not edited in the server (owner decision 2026-11-26: no editor view): the files, their NFOs and rustyfin-meta own it",
        )
        for path in (
            "/Items/{movie_id}/ExternalIdInfos",
            "/Items/{movie_id}/MetadataEditor",
            "/Items/{movie_id}/RemoteImages/Providers",
        )
    ],
    (
        "/Libraries/AvailableOptions",
        {},
        r'^HTTP ',
        "libraries are set in rustyfin.toml (owner decision 2026-11-26): the add-library dialog's options are not served",
    ),
]


def known_difference(path, query, assertion):
    """The reason `assertion` is a deliberate difference for this request, if it is one."""
    for kd_path, kd_query, assert_re, reason in KNOWN_DIFFERENCES:
        # `{movie_id}` in a known path stands for whatever id was looked up.
        kd_re = re.sub(r"\\\{\w+\\\}", "[^/]+", re.escape(kd_path))
        if (
            re.fullmatch(kd_re, path)
            # The case's query names lookups Hurl's way (`{{year}}`).
            and (
                not query
                if kd_query is None
                else all(query.get(k) in (v, "{" + v + "}") for k, v in kd_query.items())
            )
            and re.search(assert_re, assertion)
        ):
            return reason
    return None
# Looked up per server at the top of every case file, so ids never leak into the cases.
PREAMBLE = f"""GET {{{{base_url}}}}/Items
Authorization: {AUTH}
[QueryStringParams]
Recursive: true
IncludeItemTypes: Movie
HTTP 200
[Captures]
movie_id: jsonpath "$.Items[0].Id"

GET {{{{base_url}}}}/Items
Authorization: {AUTH}
[QueryStringParams]
Recursive: true
IncludeItemTypes: Series
HTTP 200
[Captures]
series_id: jsonpath "$.Items[0].Id"

GET {{{{base_url}}}}/Items
Authorization: {AUTH}
[QueryStringParams]
Recursive: true
IncludeItemTypes: MusicAlbum
HTTP 200
[Captures]
album_id: jsonpath "$.Items[0].Id"

GET {{{{base_url}}}}/Artists/AlbumArtists
Authorization: {AUTH}
HTTP 200
[Captures]
artist_id: jsonpath "$.Items[0].Id"

GET {{{{base_url}}}}/Library/VirtualFolders
Authorization: {AUTH}
HTTP 200
[Captures]
movies_lib_id: jsonpath "$[?(@.CollectionType=='movies')].ItemId"
tv_lib_id: jsonpath "$[?(@.CollectionType=='tvshows')].ItemId"
music_lib_id: jsonpath "$[?(@.CollectionType=='music')].ItemId"

GET {{{{base_url}}}}/Shows/{{{{series_id}}}}/Seasons
Authorization: {AUTH}
HTTP 200
[Captures]
season_id: jsonpath "$.Items[0].Id"

GET {{{{base_url}}}}/Items
Authorization: {AUTH}
[QueryStringParams]
Recursive: true
IncludeItemTypes: Audio
SortBy: SortName
HTTP 200
[Captures]
track_id: jsonpath "$.Items[0].Id"
"""


def _capture(path, query, name, expr):
    q = "".join(f"{k}: {v}\n" for k, v in query.items())
    return (
        f"GET {{{{base_url}}}}{path}\nAuthorization: {AUTH}\n"
        + (f"[QueryStringParams]\n{q}" if q else "")
        + f"HTTP 200\n[Captures]\n{name}: {expr}\n"
    )


# More ids, for the areas that ask about one episode, person, genre, studio, year,
# scheduled task or device. Only those areas' files open with these lookups, so the
# older areas do not change. Names go into paths URL-encoded.
EXTRA_PREAMBLE = "\n".join([
    _capture("/Items", {"Recursive": "true", "IncludeItemTypes": "Episode"}, "episode_id", 'jsonpath "$.Items[0].Id"'),
    _capture("/Persons", {}, "person_name", 'jsonpath "$.Items[0].Name" urlEncode'),
    _capture("/Genres", {}, "genre_name", 'jsonpath "$.Items[0].Name" urlEncode'),
    _capture("/Studios", {}, "studio_name", 'jsonpath "$.Items[0].Name" urlEncode'),
    _capture("/Artists/AlbumArtists", {}, "artist_name", 'jsonpath "$.Items[0].Name" urlEncode'),
    _capture("/Years", {"Recursive": "true"}, "year", 'jsonpath "$.Items[0].Name"'),
    _capture("/MusicGenres", {}, "music_genre_name", 'jsonpath "$.Items[0].Name" urlEncode'),
    _capture("/MusicGenres", {}, "music_genre_id", 'jsonpath "$.Items[0].Id"'),
    _capture("/ScheduledTasks", {}, "task_id", 'jsonpath "$[0].Id"'),
    _capture("/Devices", {}, "device_id", 'jsonpath "$.Items[0].Id"'),
])
EXTRA_AREAS = {"detail", "names", "mix", "media", "admin"}

# (area, method, path, query, needs_auth, json_body)
REQUESTS = [
    ("system", "GET", "/System/Info/Public", {}, False, None),
    ("system", "GET", "/System/Info", {}, True, None),
    ("system", "GET", "/System/Ping", {}, False, None),
    ("system", "GET", "/GetUtcTime", {}, False, None),
    ("system", "GET", "/Branding/Configuration", {}, False, None),
    ("system", "GET", "/QuickConnect/Enabled", {}, False, None),
    ("users", "GET", "/Users/Me", {}, True, None),
    ("users", "GET", "/Users", {}, True, None),
    ("users", "GET", "/Users/{user_id}", {}, True, None),
    ("library", "GET", "/Library/VirtualFolders", {}, True, None),
    ("library", "GET", "/Library/MediaFolders", {}, True, None),
    ("library", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Movie"}, True, None),
    ("library", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Series"}, True, None),
    ("library", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Episode"}, True, None),
    ("library", "GET", "/Items/{movie_id}", {}, True, None),
    ("library", "GET", "/Users/{user_id}/Items/{movie_id}", {}, True, None),
    ("library", "GET", "/Users/{user_id}/Views", {}, True, None),
    ("library", "GET", "/Items/Counts", {}, True, None),
    ("library", "GET", "/Items/Filters", {}, True, None),
    ("library", "GET", "/Genres", {}, True, None),
    ("library", "GET", "/Artists", {}, True, None),
    ("library", "GET", "/Shows/{series_id}/Seasons", {}, True, None),
    ("library", "GET", "/Shows/{series_id}/Episodes", {}, True, None),
    ("library", "GET", "/Users/{user_id}/Items/Latest", {}, True, None),
    ("playback", "POST", "/Items/{movie_id}/PlaybackInfo", {"UserId": "{user_id}"}, True, {}),
    ("sessions", "GET", "/Sessions", {}, True, None),
    # Second slice: discovery, browsing helpers, per-user lists, localisation.
    ("system", "GET", "/System/Endpoint", {}, True, None),
    ("system", "GET", "/ScheduledTasks", {}, True, None),
    ("system", "GET", "/Plugins", {}, True, None),
    ("system", "GET", "/Library/PhysicalPaths", {}, True, None),
    ("localization", "GET", "/Localization/Countries", {}, True, None),
    ("localization", "GET", "/Localization/Cultures", {}, True, None),
    ("localization", "GET", "/Localization/Options", {}, True, None),
    ("localization", "GET", "/Localization/ParentalRatings", {}, True, None),
    ("users", "GET", "/Users/{user_id}/GroupingOptions", {}, True, None),
    ("users", "GET", "/DisplayPreferences/usersettings", {"userId": "{user_id}", "client": "emby"}, True, None),
    ("browse", "GET", "/Studios", {}, True, None),
    ("browse", "GET", "/Persons", {}, True, None),
    ("browse", "GET", "/Search/Hints", {"searchTerm": "movie"}, True, None),
    ("browse", "GET", "/Shows/NextUp", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Shows/Upcoming", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/UserItems/Resume", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Users/{user_id}/Items/Resume", {}, True, None),
    ("browse", "GET", "/Movies/Recommendations", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Items/{movie_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Items/{movie_id}/Ancestors", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Items/{movie_id}/ThemeMedia", {"UserId": "{user_id}"}, True, None),
    ("browse", "GET", "/Items/{series_id}", {}, True, None),
    ("browse", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Audio"}, True, None),
    ("browse", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "MusicAlbum"}, True, None),
    ("browse", "GET", "/Items", {"ParentId": "{series_id}"}, True, None),
    ("browse", "GET", "/Items", {"Recursive": "true", "SortBy": "SortName", "SortOrder": "Ascending", "Limit": "2"}, True, None),
    ("browse", "GET", "/Items", {"Recursive": "true", "Filters": "IsUnplayed", "IncludeItemTypes": "Movie"}, True, None),
    ("browse", "GET", "/Items", {"Recursive": "true", "Fields": "Overview,Genres,People,Studios,MediaSources", "IncludeItemTypes": "Movie"}, True, None),
    ("browse", "GET", "/Items/{movie_id}/Images", {}, True, None),
    # Third slice: what Plezy asks for (its music pages, home rows and Continue
    # Watching), each a bug found in the app first (2026-11-15).
    ("music", "GET", "/Artists/AlbumArtists", {"UserId": "{user_id}", "Fields": "RecursiveItemCount,ChildCount,SortName"}, True, None),
    ("music", "GET", "/Items", {"AlbumArtistIds": "{artist_id}", "IncludeItemTypes": "MusicAlbum", "Recursive": "true", "SortBy": "PremiereDate,ProductionYear,SortName", "SortOrder": "Descending"}, True, None),
    ("music", "GET", "/Items", {"AlbumIds": "{album_id}", "IncludeItemTypes": "Audio", "Recursive": "true", "SortBy": "ParentIndexNumber,IndexNumber,SortName", "SortOrder": "Ascending", "Fields": "UserData"}, True, None),
    ("music", "GET", "/Items", {"ArtistIds": "{artist_id}", "IncludeItemTypes": "Audio", "Recursive": "true"}, True, None),
    ("music", "GET", "/Items/{album_id}", {"UserId": "{user_id}"}, True, None),
    ("music", "GET", "/Users/{user_id}/Items/Latest", {"IncludeItemTypes": "Audio", "Limit": "20"}, True, None),
    ("music", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Audio", "Filters": "IsPlayed", "SortBy": "DatePlayed", "SortOrder": "Descending"}, True, None),
    ("music", "GET", "/Shows/NextUp", {"UserId": "{user_id}", "NextUpDateCutoff": "2025-11-15T00:00:00Z", "EnableResumable": "false"}, True, None),
    ("music", "GET", "/UserItems/Resume", {"UserId": "{user_id}", "MediaTypes": "Video"}, True, None),
    ("music", "GET", "/Items", {"Recursive": "true", "Filters": "IsResumable"}, True, None),
    # Extras (roadmap 11j): a trailer and a featurette beside the test film.
    ("extras", "GET", "/Items/{movie_id}/LocalTrailers", {"UserId": "{user_id}"}, True, None),
    ("extras", "GET", "/Items/{movie_id}/SpecialFeatures", {"UserId": "{user_id}"}, True, None),
    ("extras", "GET", "/Users/{user_id}/Items/{movie_id}", {}, True, None),
    ("extras", "GET", "/Items", {"Recursive": "true", "IncludeItemTypes": "Movie"}, True, None),
    # Fourth slice (roadmap 11a): a Plezy session, 2026-11-16, exact queries.
    ("plezy", "GET", "/UserItems/Resume", {'UserId': '{user_id}', 'Limit': '21', 'Fields': 'Overview,DateCreated', 'MediaTypes': 'Video', 'Recursive': 'true', 'EnableTotalRecordCount': 'false', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Shows/NextUp", {'UserId': '{user_id}', 'Limit': '21', 'Fields': 'Overview,DateCreated', 'EnableResumable': 'false', 'NextUpDateCutoff': '2025-11-16T00:00:00Z', 'EnableTotalRecordCount': 'false', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Users/{user_id}/Items/Latest", {'Limit': '20', 'ParentId': '{movies_lib_id}', 'Fields': 'Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Users/{user_id}/Items/Latest", {'Limit': '20', 'ParentId': '{music_lib_id}', 'Fields': 'PremiereDate,OriginalTitle,SortName,DateCreated', 'EnableUserData': 'false', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'IncludeItemTypes': 'Playlist', 'Recursive': 'true', 'MediaTypes': 'Video', 'StartIndex': '0', 'Limit': '200', 'Fields': 'Overview,DateCreated,DateLastSaved,DateModified,ChildCount,Tags', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'ParentId': '{movies_lib_id}', 'Recursive': 'true', 'StartIndex': '0', 'Limit': '72', 'EnableTotalRecordCount': 'true', 'IncludeItemTypes': 'Movie', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'ParentId': '{movies_lib_id}', 'Recursive': 'true', 'StartIndex': '0', 'Limit': '72', 'EnableTotalRecordCount': 'true', 'IncludeItemTypes': 'Movie', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'NameStartsWith': 'T', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'ParentId': '{tv_lib_id}', 'Recursive': 'true', 'StartIndex': '0', 'Limit': '72', 'EnableTotalRecordCount': 'true', 'IncludeItemTypes': 'Series', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items/Filters", {'UserId': '{user_id}', 'ParentId': '{movies_lib_id}'}, True, None),
    ("plezy", "GET", "/Artists/AlbumArtists", {'UserId': '{user_id}', 'ParentId': '{music_lib_id}', 'StartIndex': '0', 'Limit': '72', 'EnableTotalRecordCount': 'true', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'IncludeItemTypes': 'BoxSet', 'Recursive': 'true', 'StartIndex': '0', 'Limit': '36', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'SearchTerm': 'test', 'Recursive': 'true', 'Limit': '100', 'IncludeItemTypes': 'Series,Episode', 'ParentId': '{tv_lib_id}', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableTotalRecordCount': 'false', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Artists", {'UserId': '{user_id}', 'SearchTerm': 'test', 'Limit': '100', 'ParentId': '{music_lib_id}', 'EnableTotalRecordCount': 'false', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Persons", {'UserId': '{user_id}', 'SearchTerm': 'test', 'PersonTypes': 'Actor,Director', 'Limit': '100', 'EnableImageTypes': 'Primary', 'ImageTypeLimit': '1', 'EnableUserData': 'false', 'EnableTotalRecordCount': 'false'}, True, None),
    ("plezy", "GET", "/Users/{user_id}/Items/{series_id}", {'Fields': 'Overview,Genres,People,Studios,ProductionLocations,Tags,Taglines,DateCreated,DateLastSaved,PremiereDate,RecursiveItemCount,ChildCount,UserData,MediaSources,OriginalTitle,SortName,Chapters,Trickplay,ProviderIds'}, True, None),
    ("plezy", "GET", "/Users/{user_id}/Items/{movie_id}", {'Fields': 'Overview,Genres,People,Studios,ProductionLocations,Tags,Taglines,DateCreated,DateLastSaved,PremiereDate,RecursiveItemCount,ChildCount,UserData,MediaSources,OriginalTitle,SortName,Chapters,Trickplay,ProviderIds'}, True, None),
    ("plezy", "GET", "/Shows/NextUp", {'SeriesId': '{series_id}', 'UserId': '{user_id}', 'Limit': '1', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated,MediaSources', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items/{movie_id}/LocalTrailers", {'UserId': '{user_id}', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items/{movie_id}/SpecialFeatures", {'UserId': '{user_id}', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Shows/{series_id}/Seasons", {'UserId': '{user_id}', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items/{series_id}/Similar", {'UserId': '{user_id}', 'Limit': '10', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Shows/{series_id}/Episodes", {'UserId': '{user_id}', 'SeasonId': '{season_id}', 'StartIndex': '0', 'Limit': '200', 'EnableTotalRecordCount': 'true', 'IsMissing': 'false', 'IsVirtualUnaired': 'false', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated,MediaSources', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Shows/{series_id}/Episodes", {'UserId': '{user_id}', 'Fields': 'UserData,PremiereDate', 'StartIndex': '0', 'Limit': '200', 'IsMissing': 'false', 'IsVirtualUnaired': 'false', 'SortBy': 'ParentIndexNumber,IndexNumber,SortName', 'SortOrder': 'Ascending,Ascending,Ascending', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'ParentId': '{season_id}', 'Fields': 'RecursiveItemCount,ChildCount,OriginalTitle,SortName,Overview,DateCreated,MediaSources', 'StartIndex': '0', 'Limit': '500', 'SortBy': 'ParentIndexNumber,IndexNumber,SortName', 'SortOrder': 'Ascending,Ascending,Ascending', 'EnableImageTypes': 'Primary,Backdrop,Logo', 'ImageTypeLimit': '3'}, True, None),
    ("plezy", "GET", "/Items", {'UserId': '{user_id}', 'ParentId': '{series_id}', 'IncludeItemTypes': 'Episode', 'Recursive': 'true', 'SortBy': 'DatePlayed', 'SortOrder': 'Descending', 'Fields': 'UserData', 'Limit': '1', 'EnableImages': 'false', 'EnableTotalRecordCount': 'false'}, True, None),
    ("plezy", "GET", "/Items", {'Ids': '{movie_id}', 'UserId': '{user_id}', 'Fields': 'CanDelete', 'EnableImages': 'false', 'EnableUserData': 'false', 'EnableTotalRecordCount': 'false'}, True, None),
    ("plezy", "POST", "/Items/{movie_id}/PlaybackInfo", {'UserId': '{user_id}', 'MediaSourceId': '{movie_id}'}, True, {}),
    ("plezy", "GET", "/MediaSegments/{movie_id}", {}, True, None),
    ("plezy", "GET", "/MediaSegments/{track_id}", {}, True, None),
    ("plezy", "GET", "/Audio/{track_id}/Lyrics", {}, True, None),
    ("plezy", "GET", "/Audio/{movie_id}/Lyrics", {}, True, None),
    # Finamp (music), from the owner's desktop session (2026-12-14 request
    # log, [Finamp] and [Dart] lines): one exact query per route shape. Its
    # Random sorts are recorded by SortName (a random first item would make
    # the shapes flaky), and its play reports and favourite writes are left
    # out (they change the parity user's data other cases read).
    ("finamp", "GET", "/Users/{user_id}/Views", {}, True, None),
    ("finamp", "GET", "/Users/{user_id}", {}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'DateCreated,SortName', 'SortOrder': 'Descending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'StartIndex': '0', 'Limit': '25'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'StartIndex': '0', 'Limit': '100'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'SearchTerm': 'test', 'StartIndex': '0', 'Limit': '100'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'Filters': 'IsFavorite', 'StartIndex': '0', 'Limit': '25'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'AlbumArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'PremiereDate,SortName', 'SortOrder': 'ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'MusicAlbum', 'ParentId': '{music_lib_id}', 'ArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'PremiereDate,SortName', 'SortOrder': 'ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Audio', 'ParentId': '{music_lib_id}', 'AlbumArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'PremiereDate,Album,ParentIndexNumber,IndexNumber,SortName', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Audio', 'ParentId': '{music_lib_id}', 'ArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'PremiereDate,Album,ParentIndexNumber,IndexNumber,SortName', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Audio', 'ParentId': '{music_lib_id}', 'AlbumArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'PlayCount,SortName', 'SortOrder': 'descending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'Limit': '5'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Audio', 'ParentId': '{music_lib_id}', 'AlbumArtistIds': '{artist_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'descending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'IsFavorite': 'true', 'Limit': '5'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Audio', 'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'DatePlayed,SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'Filters': 'IsFavorite', 'StartIndex': '0', 'Limit': '25'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Playlist', 'Recursive': 'true', 'SortBy': 'DateCreated', 'SortOrder': 'Descending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'StartIndex': '0', 'Limit': '25'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'IncludeItemTypes': 'Playlist', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'SearchTerm': 'test', 'StartIndex': '0', 'Limit': '100'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items", {'Ids': '{track_id}', 'Recursive': 'true', 'Fields': 'People'}, True, None),
    ("finamp", "GET", "/Artists/AlbumArtists", {'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'EnableUserData': 'true', 'StartIndex': '0', 'Limit': '100', 'UserId': '{user_id}'}, True, None),
    ("finamp", "GET", "/Artists/AlbumArtists", {'ParentId': '{music_lib_id}', 'Recursive': 'true', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'SearchTerm': 'test', 'EnableUserData': 'true', 'StartIndex': '0', 'Limit': '100', 'UserId': '{user_id}'}, True, None),
    ("finamp", "GET", "/Genres", {'ParentId': '{music_lib_id}', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'StartIndex': '0', 'Limit': '100'}, True, None),
    ("finamp", "GET", "/Genres", {'ParentId': '{music_lib_id}', 'Fields': 'ChildCount,DateCreated,DateLastMediaAdded,Etag,Genres,ParentId,ProviderIds,Tags,SortName', 'SortBy': 'SortName', 'SortOrder': 'Ascending', 'SearchTerm': 'test', 'StartIndex': '0', 'Limit': '100'}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items/{album_id}", {}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items/{track_id}", {}, True, None),
    ("finamp", "GET", "/Users/{user_id}/Items/{artist_id}", {}, True, None),
    ("finamp", "GET", "/Items/{track_id}/PlaybackInfo", {'UserId': '{user_id}'}, True, None),
    # Fifth slice (2026-11-22): every route Jellyfin serves that a client may read,
    # from the route catalog (tests/parity/ROUTES.md, tools/route_catalog.py). Finamp
    # played tracks from /Items/{id}/File, which no case asked and Rustyfin lacked.
    # Requests that change state (reports, writes) stay out: they change what the
    # other cases read.
    ("detail", "GET", "/Items/Root", {}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/Root", {}, True, None),
    ("detail", "GET", "/Items/{movie_id}/Intros", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/{movie_id}/Intros", {}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/{movie_id}/LocalTrailers", {}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/{movie_id}/SpecialFeatures", {}, True, None),
    ("detail", "GET", "/Items/Latest", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/UserViews", {"userId": "{user_id}"}, True, None),
    ("detail", "GET", "/UserViews/GroupingOptions", {"userId": "{user_id}"}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items", {"Recursive": "true", "IncludeItemTypes": "Movie"}, True, None),
    ("detail", "GET", "/UserItems/{movie_id}/UserData", {"userId": "{user_id}"}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/{movie_id}/UserData", {}, True, None),
    ("detail", "GET", "/Items/Filters2", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/Suggestions", {"userId": "{user_id}", "type": "Movie"}, True, None),
    ("detail", "GET", "/Items/{movie_id}/ThemeSongs", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{movie_id}/ThemeVideos", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{movie_id}/PlaybackInfo", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{episode_id}", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{season_id}", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{track_id}", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{artist_id}", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{music_lib_id}", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Users/{user_id}/Items/{music_lib_id}", {}, True, None),
    ("detail", "GET", "/Items/{episode_id}/Ancestors", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Items/{track_id}/Ancestors", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Shows/{series_id}/Episodes", {"SeasonId": "{season_id}", "UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Movies/{movie_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Shows/{series_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Trailers/{movie_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Albums/{album_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Artists/{artist_id}/Similar", {"UserId": "{user_id}"}, True, None),
    ("detail", "GET", "/Libraries/AvailableOptions", {"LibraryContentType": "movies"}, True, None),
    ("detail", "GET", "/Items/{movie_id}/ExternalIdInfos", {}, True, None),
    ("detail", "GET", "/Items/{movie_id}/MetadataEditor", {}, True, None),
    ("detail", "GET", "/Items/{movie_id}/RemoteImages/Providers", {}, True, None),
    ("detail", "GET", "/Search/Hints", {"searchTerm": "track", "IncludeItemTypes": "Audio"}, True, None),
    ("names", "GET", "/Persons/{person_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Genres/{genre_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Studios/{studio_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Artists/{artist_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Years", {"Recursive": "true", "userId": "{user_id}"}, True, None),
    ("names", "GET", "/Years/{year}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/MusicGenres", {}, True, None),
    ("names", "GET", "/MusicGenres/{music_genre_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Genres/{music_genre_name}", {"userId": "{user_id}"}, True, None),
    ("names", "GET", "/Items", {"Recursive": "true", "Genres": "{genre_name}", "IncludeItemTypes": "Movie"}, True, None),
    ("names", "GET", "/Items", {"Recursive": "true", "Years": "{year}"}, True, None),
    ("names", "GET", "/Persons/{person_name}/Images/Primary", {}, False, None),
    ("names", "GET", "/Genres/{genre_name}/Images/Primary", {}, False, None),
    ("mix", "GET", "/Songs/{track_id}/InstantMix", {"UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/Albums/{album_id}/InstantMix", {"UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/Artists/{artist_id}/InstantMix", {"UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/Items/{track_id}/InstantMix", {"UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/Artists/InstantMix", {"id": "{artist_id}", "UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/MusicGenres/{music_genre_name}/InstantMix", {"UserId": "{user_id}"}, True, None),
    ("mix", "GET", "/MusicGenres/InstantMix", {"id": "{music_genre_id}", "UserId": "{user_id}"}, True, None),
    ("media", "GET", "/Items/{track_id}/File", {}, True, None),
    ("media", "GET", "/Items/{track_id}/Download", {}, True, None),
    ("media", "GET", "/Items/{movie_id}/File", {}, True, None),
    ("media", "GET", "/Audio/{track_id}/stream", {"static": "true"}, True, None),
    ("media", "HEAD", "/Audio/{track_id}/stream", {"static": "true"}, True, None),
    ("media", "GET", "/Audio/{track_id}/universal", {"UserId": "{user_id}", "Container": "mp3,flac,aac,m4a,ogg,opus,wav", "TranscodingContainer": "mp3", "TranscodingProtocol": "http", "AudioCodec": "mp3"}, True, None),
    ("media", "GET", "/Videos/{movie_id}/stream", {"static": "true"}, True, None),
    ("media", "HEAD", "/Videos/{movie_id}/stream", {"static": "true"}, True, None),
    ("media", "GET", "/Videos/{movie_id}/AdditionalParts", {"userId": "{user_id}"}, True, None),
    ("media", "GET", "/Playback/BitrateTest", {"size": "1000"}, True, None),
    ("media", "GET", "/FallbackFont/Fonts", {}, True, None),
    ("media", "GET", "/Items/{album_id}/Images", {}, True, None),
    ("media", "GET", "/Items/{track_id}/Images/Primary", {}, False, None),
    ("media", "GET", "/Users/{user_id}/Images/Primary", {}, False, None),
    ("media", "GET", "/UserImage", {"userId": "{user_id}"}, False, None),
    ("media", "GET", "/Branding/Css", {}, False, None),
    ("media", "GET", "/Branding/Css.css", {}, False, None),
    ("media", "GET", "/Branding/Splashscreen", {}, False, None),
    ("media", "GET", "/Videos/{movie_id}/Trickplay/320/tiles.m3u8", {}, True, None),
    ("admin", "GET", "/System/Configuration", {}, True, None),
    ("admin", "GET", "/System/Configuration/network", {}, True, None),
    ("admin", "GET", "/System/Configuration/MetadataOptions/Default", {}, True, None),
    ("admin", "GET", "/System/Logs", {}, True, None),
    ("admin", "GET", "/System/ActivityLog/Entries", {"limit": "5"}, True, None),
    ("admin", "GET", "/Auth/Keys", {}, True, None),
    ("admin", "GET", "/Auth/Providers", {}, True, None),
    ("admin", "GET", "/Auth/PasswordResetProviders", {}, True, None),
    ("admin", "GET", "/Devices", {}, True, None),
    ("admin", "GET", "/Devices/Info", {"id": "{device_id}"}, True, None),
    ("admin", "GET", "/ScheduledTasks/{task_id}", {}, True, None),
    ("admin", "GET", "/Environment/Drives", {}, True, None),
    ("admin", "GET", "/Environment/DefaultDirectoryBrowser", {}, True, None),
    ("admin", "GET", "/Environment/ParentPath", {"path": "/media"}, True, None),
    ("admin", "GET", "/Startup/Configuration", {}, True, None),
    ("admin", "GET", "/Startup/User", {}, True, None),
    ("admin", "GET", "/Users/Public", {}, False, None),
    ("admin", "GET", "/Items/{movie_id}/RemoteSearch/Subtitles/eng", {}, True, None),
    ("admin", "GET", "/Audio/{track_id}/RemoteSearch/Lyrics", {}, True, None),
]


def kubectl(*args, stdin=None):
    return subprocess.run(
        [KUBECTL, "-n", NS, *args], input=stdin, capture_output=True, text=True, check=False
    )


def hurl_json(hurl_text, variables):
    """Run a Hurl file in the runner pod and return the parsed `--json` result."""
    put = kubectl("exec", "-i", RUNNER, "--", "sh", "-c", "cat > /tmp/rec.hurl", stdin=hurl_text)
    if put.returncode:
        sys.exit(f"cannot write to runner: {put.stderr}")
    args = ["exec", RUNNER, "--", "hurl", "--json", "--no-color"]
    for k, v in variables.items():
        args += ["--variable", f"{k}={v}"]
    args.append("/tmp/rec.hurl")
    run = kubectl(*args)
    try:
        return json.loads(run.stdout)
    except json.JSONDecodeError:
        sys.exit(f"hurl gave no JSON:\n{run.stdout[:400]}\n{run.stderr[:400]}")


def login():
    text = f"""POST {{{{base_url}}}}/Users/AuthenticateByName
Content-Type: application/json
Authorization: MediaBrowser Client="parity", Device="parity", DeviceId="rec-1", Version="1.0"
{{ "Username": "parity", "Pw": "parity-pass" }}
HTTP 200
[Captures]
token: jsonpath "$.AccessToken"
user_id: jsonpath "$.User.Id"
"""
    res = hurl_json(text, {"base_url": JELLYFIN})
    caps = {c["name"]: c["value"] for c in res["entries"][0]["captures"]}
    return caps["token"], caps["user_id"]


def lookup_ids(token):
    res = hurl_json(PREAMBLE + "\n" + EXTRA_PREAMBLE, {"base_url": JELLYFIN, "token": token})
    ids = {}
    for entry in res["entries"]:
        for c in entry.get("captures", []):
            ids[c["name"]] = c["value"]
    return ids


def kind(value):
    if isinstance(value, bool):
        return "isBoolean"
    if isinstance(value, (int, float)):
        # C# serialises a whole double as `24`, Rust an f64 as `24.0`: both are numbers.
        return "isNumber"
    if isinstance(value, str):
        return "isString"
    return "exists"


def shape(node, path, out, depth=0):
    """Assertions for each key of a JSON value: present, and the same kind."""
    if isinstance(node, dict):
        for key, val in node.items():
            if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", key):
                continue  # keys like "en-US" need bracket syntax; not worth the noise
            if re.fullmatch(r"[0-9a-f]{16,}", key):
                continue  # a content hash (ImageBlurHashes.Primary.<hash>), differs per server
            child = f"{path}.{key}"
            if isinstance(val, list):
                out.append(f'jsonpath "{child}" isCollection')
                if val and depth < 3:
                    shape(val[0], f"{child}[0]", out, depth + 1)
            elif isinstance(val, dict):
                out.append(f'jsonpath "{child}" exists')
                if depth < 3:
                    shape(val, child, out, depth + 1)
            elif val is None:
                # Jellyfin sent null: there is no type to hold Rustyfin to, and a
                # server that omits the key says the same thing as one sending null.
                continue
            else:
                out.append(f'jsonpath "{child}" {kind(val)}')
    elif isinstance(node, list):
        out.append(f'jsonpath "{path}" isCollection')
        # A top-level list (LocalTrailers, Ancestors, /Users): hold its
        # first element to the same shape too, so an empty answer fails.
        if node and depth < 3:
            out.append(f'jsonpath "{path}[0]" exists')
            shape(node[0], f"{path}[0]", out, depth + 1)


def fetch(method, path, query, auth, body, token, variables):
    """Ask Jellyfin; return (status, content_type, parsed_json_or_None)."""
    q = "".join(f"{k}: {v}\n" for k, v in query.items())
    text = f"{method} {{{{base_url}}}}{path}\n"
    if auth:
        text += f"Authorization: {AUTH}\n"
    if body is not None:
        text += "Content-Type: application/json\n"
    if q:
        text += "[QueryStringParams]\n" + q
    if body is not None:
        text += json.dumps(body) + "\n"
    # Only captures that cannot fail: a header capture on a response without that
    # header aborts the entry and loses the body with it.
    text += "HTTP *\n[Captures]\nbody: body\n"
    res = hurl_json(text, {"base_url": JELLYFIN, "token": token, **variables})
    entry0 = res["entries"][0]
    caps = {c["name"]: c["value"] for c in entry0.get("captures", [])}
    response = entry0["calls"][-1]["response"]
    ctype = next(
        (h["value"] for h in response.get("headers", []) if h["name"].lower() == "content-type"),
        "",
    )
    parsed = None
    try:
        parsed = json.loads(caps["body"])
    except (json.JSONDecodeError, TypeError, KeyError):
        pass
    return int(response["status"]), ctype, parsed


def entry(method, path, query, auth, body, status, ctype, parsed):
    text = f"{method} {{{{base_url}}}}{path}\n"
    if auth:
        text += f"Authorization: {AUTH}\n"
    if body is not None:
        text += "Content-Type: application/json\n"
    if query:
        text += "[QueryStringParams]\n" + "".join(f"{k}: {v}\n" for k, v in query.items())
    if body is not None:
        text += json.dumps(body) + "\n"
    reason = known_difference(path, query, f"HTTP {status}")
    if reason:
        # The status itself differs on purpose: nothing of the answer is held.
        return text + f"HTTP *\n# known difference, not asserted: HTTP {status} and its body ({reason})\n"
    text += f"HTTP {status}\n[Asserts]\n"
    asserts = []
    if ctype:
        asserts.append(f'header "Content-Type" contains "{ctype.split(";")[0].strip()}"')
    if parsed is not None:
        shape(parsed, "$", asserts)
    for i, assertion in enumerate(asserts):
        reason = known_difference(path, query, assertion)
        if reason:
            asserts[i] = f"# known difference, not asserted: {assertion} ({reason})"
    if not asserts:
        return text[: -len("[Asserts]\n")]
    return text + "\n".join(asserts) + "\n"


def main():
    only = sys.argv[1] if len(sys.argv) > 1 else None
    token, user_id = login()
    variables = {"user_id": user_id, **lookup_ids(token)}
    print("ids:", {k: v[:8] for k, v in variables.items()}, file=sys.stderr)

    by_area = {}
    for area, method, path, query, auth, body in REQUESTS:
        if only and area != only:
            continue
        sub = {k: v.format(**variables) if isinstance(v, str) else v for k, v in query.items()}
        real_path = path.format(**variables)
        status, ctype, parsed = fetch(method, real_path, sub, auth, body, token, variables)
        # The emitted file keeps {{placeholders}}, resolved per server by the preamble.
        emitted_path = re.sub(r"\{(\w+)\}", r"{{\1}}", path)
        emitted_query = {k: re.sub(r"\{(\w+)\}", r"{{\1}}", v) if isinstance(v, str) else v for k, v in query.items()}
        by_area.setdefault(area, []).append(
            entry(method, emitted_path, emitted_query, auth, body, status, ctype, parsed)
        )
        print(f"  {area:9} {method:4} {real_path[:60]:60} -> {status}", file=sys.stderr)

    OUT.mkdir(parents=True, exist_ok=True)
    for area, entries in by_area.items():
        header = (
            f"# Parity: {area}. Generated by tests/parity/gen/record.py from a real Jellyfin;\n"
            "# do not edit by hand, edit REQUESTS and regenerate.\n"
            "# Variables: base_url, token, user_id.\n\n"
        )
        preamble = PREAMBLE + ("\n" + EXTRA_PREAMBLE if area in EXTRA_AREAS else "")
        (OUT / f"{area}.hurl").write_text(header + preamble + "\n".join(entries))
        print(f"wrote {OUT / f'{area}.hurl'} ({len(entries)} requests)", file=sys.stderr)


if __name__ == "__main__":
    main()
