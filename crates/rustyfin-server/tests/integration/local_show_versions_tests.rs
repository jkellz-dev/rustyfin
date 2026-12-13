//! A show's copies in two folders of one library are one show: matching
//! seasons and episodes become versions, the rest move under it, and taking
//! one copy away gives the other its own back (rustyfin-1e1).
use crate::common;

use rustyfin_data::repo::{links, media_items};
use uuid::Uuid;

struct Row {
    parent: Option<Uuid>,
    series: Option<Uuid>,
    owner: Option<Uuid>,
}

async fn row(app: &common::TestApp, id: Uuid) -> Row {
    let (parent, series, owner): (Option<Uuid>, Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT parent_id, series_id, owner_id FROM media_items WHERE id = $1")
            .bind(id)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    Row {
        parent,
        series,
        owner,
    }
}

async fn item(
    app: &common::TestApp,
    lib: Uuid,
    kind: &str,
    path: &str,
    parent: Option<Uuid>,
    series: Option<Uuid>,
    numbers: (Option<i32>, Option<i32>),
) -> Uuid {
    let id = app.create_media_item("Show", kind, lib, parent).await;
    sqlx::query(
        "UPDATE media_items SET path = $2, series_id = $3, \
         season_id = CASE WHEN item_type = 'Episode' THEN parent_id END, \
         parent_index_number = $4, index_number = $5, \
         external_ids = CASE WHEN item_type = 'Series' THEN '{\"Tvdb\": \"81189\"}'::jsonb END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(path)
    .bind(series)
    .bind(numbers.0)
    .bind(numbers.1)
    .execute(&app.pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn a_shows_copies_in_two_folders_are_one_show() {
    let app = common::TestApp::new().await;
    let (user, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("TV", "tvshows").await;
    let a = item(&app, lib, "Series", "/tv/Show", None, None, (None, None)).await;
    let a1 = item(
        &app,
        lib,
        "Season",
        "/tv/Show/Season 1",
        Some(a),
        Some(a),
        (None, Some(1)),
    )
    .await;
    let a11 = item(
        &app,
        lib,
        "Episode",
        "/tv/Show/Season 1/e1.mkv",
        Some(a1),
        Some(a),
        (Some(1), Some(1)),
    )
    .await;
    let _a12 = item(
        &app,
        lib,
        "Episode",
        "/tv/Show/Season 1/e2.mkv",
        Some(a1),
        Some(a),
        (Some(1), Some(2)),
    )
    .await;
    // Four episodes here, three in the other folder: this copy is the show.
    for n in [4, 5] {
        item(
            &app,
            lib,
            "Episode",
            &format!("/tv/Show/Season 1/e{n}.mkv"),
            Some(a1),
            Some(a),
            (Some(1), Some(n)),
        )
        .await;
    }
    let b = item(
        &app,
        lib,
        "Series",
        "/tv_kids/Show",
        None,
        None,
        (None, None),
    )
    .await;
    let b1 = item(
        &app,
        lib,
        "Season",
        "/tv_kids/Show/Season 1",
        Some(b),
        Some(b),
        (None, Some(1)),
    )
    .await;
    let b2 = item(
        &app,
        lib,
        "Season",
        "/tv_kids/Show/Season 2",
        Some(b),
        Some(b),
        (None, Some(2)),
    )
    .await;
    let b11 = item(
        &app,
        lib,
        "Episode",
        "/tv_kids/Show/Season 1/e1.mkv",
        Some(b1),
        Some(b),
        (Some(1), Some(1)),
    )
    .await;
    let b13 = item(
        &app,
        lib,
        "Episode",
        "/tv_kids/Show/Season 1/e3.mkv",
        Some(b1),
        Some(b),
        (Some(1), Some(3)),
    )
    .await;
    let b21 = item(
        &app,
        lib,
        "Episode",
        "/tv_kids/Show/Season 2/e1.mkv",
        Some(b2),
        Some(b),
        (Some(2), Some(1)),
    )
    .await;
    sqlx::query(
        "INSERT INTO user_data (user_id, item_id, played, play_count) VALUES ($1, $2, true, 1)",
    )
    .bind(user)
    .bind(b11)
    .execute(&app.pool)
    .await
    .unwrap();

    links::merge(&app.pool).await.unwrap();
    for _ in 0..2 {
        // The same after another pass: nothing moves twice.
        assert_eq!(
            row(&app, b).await.owner,
            Some(a),
            "the copy with more episodes is the show"
        );
        assert_eq!(
            row(&app, b1).await.owner,
            Some(a1),
            "season 1 is a version of the show's"
        );
        let s2 = row(&app, b2).await;
        assert_eq!(
            (s2.parent, s2.series, s2.owner),
            (Some(a), Some(a), None),
            "season 2 moves in"
        );
        assert_eq!(
            row(&app, b11).await.owner,
            Some(a11),
            "episode 1 is a version"
        );
        let e13 = row(&app, b13).await;
        assert_eq!(
            (e13.parent, e13.series, e13.owner),
            (Some(a1), Some(a), None),
            "episode 3 moves in"
        );
        let e21 = row(&app, b21).await;
        assert_eq!((e21.parent, e21.series), (Some(b2), Some(a)));
        links::merge(&app.pool).await.unwrap();
    }
    let watched: Option<bool> =
        sqlx::query_scalar("SELECT played FROM user_data WHERE user_id = $1 AND item_id = $2")
            .bind(user)
            .bind(a11)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    assert_eq!(watched, Some(true), "watched moves to the show's episode");

    let (_, shows) = app
        .get("/Items?Recursive=true&IncludeItemTypes=Series", &token)
        .await;
    assert_eq!(shows["Items"].as_array().map(Vec::len), Some(1), "{shows}");
    let (_, eps) = app
        .get(&format!("/Shows/{}/Episodes", a.simple()), &token)
        .await;
    let mut ids: Vec<String> = eps["Items"]
        .as_array()
        .unwrap_or_else(|| panic!("{eps}"))
        .iter()
        .map(|e| e["Id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    assert_eq!(ids.len(), 6, "S1E1 to S1E5, S2E1: {eps}");

    // The first copy's folder goes: the other is a show of its own again,
    // all its episodes with it, the watched episode watched again.
    media_items::delete_under_path(&app.pool, "/tv/Show")
        .await
        .unwrap();
    links::merge(&app.pool).await.unwrap();
    assert_eq!(row(&app, b).await.owner, None);
    let e11 = row(&app, b11).await;
    assert_eq!(
        (e11.parent, e11.series, e11.owner),
        (Some(b1), Some(b), None)
    );
    let e13 = row(&app, b13).await;
    assert_eq!((e13.parent, e13.series), (Some(b1), Some(b)));
    let s2 = row(&app, b2).await;
    assert_eq!((s2.parent, s2.series), (Some(b), Some(b)));
    assert_eq!(row(&app, b21).await.series, Some(b));
    let watched: Option<bool> =
        sqlx::query_scalar("SELECT played FROM user_data WHERE user_id = $1 AND item_id = $2")
            .bind(user)
            .bind(b11)
            .fetch_optional(&app.pool)
            .await
            .unwrap();
    assert_eq!(watched, Some(true), "given back by its show's ids");
    app.cleanup().await;
}
