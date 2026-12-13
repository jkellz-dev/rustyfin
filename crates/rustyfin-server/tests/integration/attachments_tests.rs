//! A video's attachments (fonts for ASS subtitles) in PlaybackInfo, and an
//! unknown one asked for (rustyfin-oa9.1). Taking one out with ffmpeg is
//! tested in rustyfin-media (the build machine has no ffmpeg).
use crate::common;

use axum::http::StatusCode;
use rustyfin_data::repo::media_streams;
use rustyfin_models::data::MediaAttachment;

#[tokio::test]
async fn playback_info_lists_a_videos_fonts() {
    let app = common::TestApp::new().await;
    let (_, token) = app.create_user("viewer", false).await;
    let lib = app.create_library("Anime", "movies").await;
    let film = app.create_media_item("Mononoke", "Movie", lib, None).await;
    sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type, codec, is_default, time_base) \
         VALUES ($1, 0, 'Video', 'h264', true, '1/1000'), ($1, 2, 'Subtitle', 'ass', true, '1/1000')",
    )
    .bind(film)
    .execute(&app.pool)
    .await
    .unwrap();
    assert!(
        media_streams::lacks_details(&app.pool, film).await.unwrap(),
        "styled subtitles, fonts never looked for: probe again"
    );
    media_streams::replace_attachments(
        &app.pool,
        film,
        &[MediaAttachment {
            index: 3,
            codec: Some("ttf".into()),
            file_name: Some("Arial.ttf".into()),
            mime_type: Some("font/ttf".into()),
        }],
    )
    .await
    .unwrap();
    assert!(!media_streams::lacks_details(&app.pool, film).await.unwrap());

    let id = film.simple();
    let (status, info) = app.get(&format!("/Items/{id}/PlaybackInfo"), &token).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    let font = &info["MediaSources"][0]["MediaAttachments"][0];
    assert_eq!(font["FileName"], "Arial.ttf", "{info}");
    assert_eq!(font["MimeType"], "font/ttf", "{info}");
    assert_eq!(
        font["DeliveryUrl"],
        format!("/Videos/{id}/{id}/Attachments/3"),
        "{info}"
    );

    let (status, _, _) = app
        .get_bytes(&format!("/Videos/{id}/{id}/Attachments/9"), &token)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    app.cleanup().await;
}
