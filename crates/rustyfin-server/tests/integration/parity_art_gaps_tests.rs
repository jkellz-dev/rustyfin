//! Gaps the parity run with artwork found (2026-12-14): borrowed art on
//! extras and ancestors, music fields on Similar, artists' genres, and the
//! fields Finamp asks `/Genres` for.
use crate::common;

use axum::http::StatusCode;
use rustyfin_models::data::{Data, MediaItemStore};
use uuid::Uuid;

async fn image(app: &common::TestApp, item: Uuid, kind: &str, path: &str) {
    sqlx::query(
        "INSERT INTO images (entity_id, image_type, path, image_index) VALUES ($1, $2, $3, 0)",
    )
    .bind(item)
    .bind(kind)
    .bind(path)
    .execute(&app.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn an_extra_shows_its_films_backdrop() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Movies", "movies").await;
    let film = app.create_media_item("Film", "Movie", lib, None).await;
    image(&app, film, "Backdrop", "/m/film/fanart.jpg").await;
    let trailer = app.create_media_item("Trailer", "Trailer", lib, None).await;
    sqlx::query("UPDATE media_items SET owner_id = $2, extra_type = 'Trailer' WHERE id = $1")
        .bind(trailer)
        .bind(film)
        .execute(&app.pool)
        .await
        .unwrap();
    let (status, body) = app
        .get(
            &format!(
                "/Items/{}/LocalTrailers?UserId={}",
                film.simple(),
                uid.simple()
            ),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let extra = &body[0];
    assert_eq!(
        extra["ParentBackdropItemId"],
        film.simple().to_string(),
        "{body}"
    );
    let tag = extra["ParentBackdropImageTags"][0]
        .as_str()
        .unwrap_or_else(|| panic!("{body}"));
    assert!(
        extra["ImageBlurHashes"]["Backdrop"][tag].is_string(),
        "{body}"
    );
    app.cleanup().await;
}

#[tokio::test]
async fn a_season_among_ancestors_names_its_shows_art() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Shows", "tvshows").await;
    let show = app.create_media_item("Show", "Series", lib, None).await;
    image(&app, show, "Primary", "/s/show/poster.jpg").await;
    image(&app, show, "Backdrop", "/s/show/fanart.jpg").await;
    let season = app
        .create_media_item("Season 1", "Season", lib, Some(show))
        .await;
    let episode = app
        .create_media_item("Pilot", "Episode", lib, Some(season))
        .await;
    sqlx::query("UPDATE media_items SET series_id = $2 WHERE id = ANY($1)")
        .bind(vec![season, episode])
        .bind(show)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_items SET season_id = $2 WHERE id = $1")
        .bind(episode)
        .bind(season)
        .execute(&app.pool)
        .await
        .unwrap();
    let (status, body) = app
        .get(
            &format!(
                "/Items/{}/Ancestors?UserId={}",
                episode.simple(),
                uid.simple()
            ),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let s = body
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["Type"] == "Season")
        .unwrap_or_else(|| panic!("{body}"));
    assert!(s["SeriesPrimaryImageTag"].is_string(), "{body}");
    assert!(s["ParentBackdropImageTags"][0].is_string(), "{body}");
    app.cleanup().await;
}

#[tokio::test]
async fn an_artist_has_its_tracks_genres_and_genres_carry_asked_fields() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let music = app.create_library("Music", "music").await;
    let artist = app
        .create_media_item("Altin Gun", "MusicArtist", music, None)
        .await;
    let album = app
        .create_media_item("Alem", "MusicAlbum", music, Some(artist))
        .await;
    let track = app
        .create_media_item("Kara Toprak", "Audio", music, Some(album))
        .await;
    sqlx::query("UPDATE media_items SET genres = ARRAY['Psych'], series_id = $2 WHERE id = $1")
        .bind(track)
        .bind(artist)
        .execute(&app.pool)
        .await
        .unwrap();
    app.data
        .media_items()
        .album_genres_from_tracks(music)
        .await
        .unwrap();
    let (_, body) = app
        .get(
            &format!("/Users/{}/Items/{}", uid.simple(), artist.simple()),
            &token,
        )
        .await;
    assert_eq!(body["GenreItems"][0]["Name"], "Psych", "{body}");

    let fields = "ChildCount,DateCreated,Etag,Genres,ParentId,ProviderIds,Tags,SortName";
    let (status, body) = app
        .get(
            &format!(
                "/Genres?ParentId={}&Fields={fields}&SortBy=SortName",
                music.simple()
            ),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let g = &body["Items"][0];
    assert_eq!(g["Name"], "Psych", "{body}");
    for key in ["Etag", "DateCreated", "SortName"] {
        assert!(g[key].is_string(), "{key}: {body}");
    }
    for key in ["Genres", "GenreItems", "Tags"] {
        assert!(g[key].is_array(), "{key}: {body}");
    }
    assert!(g["ProviderIds"].is_object(), "{body}");
    app.cleanup().await;
}

#[tokio::test]
async fn similar_albums_name_their_artists() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("viewer", false).await;
    let music = app.create_library("Music", "music").await;
    let artist = app
        .create_media_item("Altin Gun", "MusicArtist", music, None)
        .await;
    let mut albums = Vec::new();
    for name in ["Alem", "Gece"] {
        let album = app
            .create_media_item(name, "MusicAlbum", music, Some(artist))
            .await;
        sqlx::query("UPDATE media_items SET genres = ARRAY['Psych'], series_id = $2, series_name = 'Altin Gun' WHERE id = $1")
            .bind(album)
            .bind(artist)
            .execute(&app.pool)
            .await
            .unwrap();
        albums.push(album);
    }
    let (status, body) = app
        .get(
            &format!(
                "/Albums/{}/Similar?UserId={}",
                albums[0].simple(),
                uid.simple()
            ),
            &token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let other = &body["Items"][0];
    assert_eq!(other["Name"], "Gece", "{body}");
    assert_eq!(other["AlbumArtist"], "Altin Gun", "{body}");
    assert_eq!(other["AlbumArtists"][0]["Name"], "Altin Gun", "{body}");
    app.cleanup().await;
}

#[tokio::test]
async fn a_search_hint_names_its_backdrop_as_jellyfin_does() {
    let app = common::TestApp::new().await;
    let (_uid, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Movies", "movies").await;
    let film = app
        .create_media_item("Lantern Film", "Movie", lib, None)
        .await;
    image(&app, film, "Backdrop", "/m/film/fanart.jpg").await;
    image(&app, film, "Primary", "/m/film/poster.jpg").await;
    sqlx::query("UPDATE images SET width = 600, height = 900 WHERE entity_id = $1 AND image_type = 'Primary'")
        .bind(film)
        .execute(&app.pool)
        .await
        .unwrap();
    let (status, body) = app.get("/Search/Hints?searchTerm=lantern", &token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hint = &body["SearchHints"][0];
    assert!(hint["BackdropImageTag"].is_string(), "{body}");
    assert_eq!(
        hint["BackdropImageItemId"],
        film.simple().to_string(),
        "{body}"
    );
    assert!(hint.get("BackdropImageTags").is_none(), "{body}");
    let ratio = hint["PrimaryImageAspectRatio"]
        .as_f64()
        .unwrap_or_else(|| panic!("{body}"));
    assert!((ratio - 600.0 / 900.0).abs() < 1e-9, "{body}");
    app.cleanup().await;
}

/// Finamp's Favorites download asks `/Artists?Filters=IsFavorite` and takes
/// every track of each artist back. Answering with every artist downloaded
/// the whole library (owner, 2026-12-14: 2,365 tracks for 14 albums).
#[tokio::test]
async fn artists_honour_the_favourite_filter() {
    let app = common::TestApp::new().await;
    let (uid, token) = app.create_user("listener", false).await;
    let music = app.create_library("Music", "music").await;
    let mut artists = Vec::new();
    for name in ["Blakroc", "Madlib", "Sheherazaad"] {
        let artist = app
            .create_media_item(name, "MusicArtist", music, None)
            .await;
        app.create_media_item(&format!("{name} LP"), "MusicAlbum", music, Some(artist))
            .await;
        artists.push(artist);
    }
    let (status, _) = app
        .post(
            &format!(
                "/Users/{}/FavoriteItems/{}",
                uid.simple(),
                artists[1].simple()
            ),
            &serde_json::json!({}),
            &token,
        )
        .await;
    assert!(status.is_success(), "{status}");
    for path in [
        "/Artists?Filters=IsFavorite",
        "/Artists?IsFavorite=true",
        "/Artists/AlbumArtists?Filters=IsFavorite,IsUnplayed",
    ] {
        let (status, body) = app.get(path, &token).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert_eq!(body["TotalRecordCount"], 1, "{path}: {body}");
        assert_eq!(body["Items"][0]["Name"], "Madlib", "{path}: {body}");
    }
    let (_, body) = app.get("/Artists?IsFavorite=false", &token).await;
    assert_eq!(body["TotalRecordCount"], 2, "{body}");
    let (_, body) = app.get("/Artists", &token).await;
    assert_eq!(body["TotalRecordCount"], 3, "{body}");
    app.cleanup().await;
}
