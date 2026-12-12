//! Every browse route lists a merged title once and a friend-only title like
//! any other (roadmap 16b.5, rustyfin-t88.9). The fixture is what a link sync
//! and merge leave: a local film, a friend's copy of it merged in as a
//! version (`owner_id`), and a film only the friend has (`link_id`, no
//! owner). A route that forgets the `owner_id` rule lists the film twice
//! (owner, 2026-12-03 and 2026-12-11: More Like This and search in Plezy).
use crate::common;

use axum::http::StatusCode;
use serde_json::Value;
use uuid::Uuid;

struct Fixture {
    app: common::TestApp,
    user: Uuid,
    token: String,
    lib: Uuid,
    heat: Uuid,
    ronin: Uuid,
    person: Uuid,
}

async fn fixture() -> Fixture {
    let app = common::TestApp::new().await;
    let (user, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Films", "movies").await;
    let link = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO links (id, name, kind, url) VALUES ($1, 'friend', 'jellyfin', 'http://x')",
    )
    .bind(link)
    .execute(&app.pool)
    .await
    .unwrap();
    let heat = app.create_media_item("Heat", "Movie", lib, None).await;
    let copy = app.create_media_item("Heat", "Movie", lib, None).await;
    let ronin = app.create_media_item("Ronin", "Movie", lib, None).await;
    sqlx::query(
        "UPDATE media_items SET genres = ARRAY['Crime'], studios = ARRAY['Warner'], \
         production_year = 1995, date_created = now() WHERE id = ANY($1)",
    )
    .bind(vec![heat, copy, ronin])
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE media_items SET link_id = $2, remote_id = id::text, owner_id = $3, \
         extra_type = 'Version' WHERE id = $1",
    )
    .bind(copy)
    .bind(link)
    .bind(heat)
    .execute(&app.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE media_items SET link_id = $2, remote_id = id::text WHERE id = $1")
        .bind(ronin)
        .bind(link)
        .execute(&app.pool)
        .await
        .unwrap();
    let (person,): (Uuid,) = sqlx::query_as(
        "INSERT INTO people (name, person_type) VALUES ('Robert De Niro', 'Actor') RETURNING id",
    )
    .fetch_one(&app.pool)
    .await
    .unwrap();
    for item in [heat, copy, ronin] {
        sqlx::query(
            "INSERT INTO media_item_people (item_id, person_id, role) VALUES ($1, $2, 'Lead')",
        )
        .bind(item)
        .bind(person)
        .execute(&app.pool)
        .await
        .unwrap();
    }
    Fixture {
        app,
        user,
        token,
        lib,
        heat,
        ronin,
        person,
    }
}

fn sorted_names(body: &Value) -> Vec<String> {
    let items = body["Items"].as_array().or_else(|| body.as_array());
    let mut n: Vec<String> = items
        .unwrap_or_else(|| panic!("no items: {body}"))
        .iter()
        .map(|i| i["Name"].as_str().unwrap_or_default().to_string())
        .collect();
    n.sort();
    n
}

#[tokio::test]
async fn every_browse_route_lists_a_merged_title_once() {
    let f = fixture().await;
    let (u, lib, p) = (
        f.user.simple().to_string(),
        f.lib.simple().to_string(),
        f.person.simple().to_string(),
    );
    let both = ["Heat", "Ronin"];
    let routes = [
        "/Items?Recursive=true&IncludeItemTypes=Movie".to_string(),
        format!("/Items?Recursive=true&ParentId={lib}"),
        "/Items?Recursive=true&IncludeItemTypes=Movie&SortBy=SortName".to_string(),
        "/Items?Recursive=true&IncludeItemTypes=Movie&SortBy=DateCreated&SortOrder=Descending"
            .to_string(),
        "/Items?Recursive=true&IncludeItemTypes=Movie&Genres=Crime".to_string(),
        "/Items?Recursive=true&IncludeItemTypes=Movie&Studios=Warner".to_string(),
        "/Items?Recursive=true&IncludeItemTypes=Movie&Years=1995".to_string(),
        format!("/Items?Recursive=true&IncludeItemTypes=Movie&PersonIds={p}"),
        format!("/Users/{u}/Items/Latest?ParentId={lib}&GroupItems=false"),
    ];
    for route in &routes {
        let (status, body) = f.app.get(route, &f.token).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        assert_eq!(sorted_names(&body), both, "{route}: {body}");
        if let Some(total) = body["TotalRecordCount"].as_i64() {
            assert_eq!(total, 2, "{route}: {body}");
        }
    }

    // Name lists count each title once.
    for (route, name) in [
        ("/Genres?Recursive=true&IncludeItemTypes=Movie", "Crime"),
        ("/Studios?Recursive=true&IncludeItemTypes=Movie", "Warner"),
        ("/Persons?Recursive=true", "Robert De Niro"),
    ] {
        let (status, body) = f.app.get(route, &f.token).await;
        assert_eq!(status, StatusCode::OK, "{route}: {body}");
        let names = sorted_names(&body);
        assert_eq!(
            names.iter().filter(|n| *n == name).count(),
            1,
            "{route}: {body}"
        );
    }

    // More Like This: neither the title nor its copy is like the title.
    let (_, body) = f
        .app
        .get(&format!("/Items/{}/Similar", f.heat.simple()), &f.token)
        .await;
    assert_eq!(sorted_names(&body), ["Ronin"], "{body}");
    let (_, body) = f
        .app
        .get(&format!("/Items/{}/Similar", f.ronin.simple()), &f.token)
        .await;
    assert_eq!(sorted_names(&body), ["Heat"], "{body}");
    f.app.cleanup().await;
}

#[tokio::test]
async fn resume_lists_a_merged_title_once() {
    let f = fixture().await;
    for item in [f.heat, f.ronin] {
        sqlx::query(
            "INSERT INTO user_data (user_id, item_id, playback_position_ticks, last_played_date) \
             VALUES ($1, $2, 600000000, now())",
        )
        .bind(f.user)
        .bind(item)
        .execute(&f.app.pool)
        .await
        .unwrap();
    }
    let route = format!("/UserItems/Resume?UserId={}", f.user.simple());
    let (status, body) = f.app.get(&route, &f.token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(sorted_names(&body), ["Heat", "Ronin"], "{body}");
    f.app.cleanup().await;
}
