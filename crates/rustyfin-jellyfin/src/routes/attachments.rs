//! Files a video's container carries (fonts for ASS subtitles), as Jellyfin
//! serves them (`/Videos/{id}/{source}/Attachments/{index}`) and lists them
//! in PlaybackInfo's `MediaAttachments` (rustyfin-oa9.1).

use axum::{
    body::Body,
    extract::{Path, State},
    http::{StatusCode, header},
    response::Response,
};
use rustyfin_models::data::{Data, MediaItemStore, MediaStreamStore};
use uuid::Uuid;

use crate::auth::middleware::AuthenticatedUser;
use crate::dto::playback::PlaybackInfoResponse;
use crate::error::ApiError;
use crate::router::AppState;

/// List each local source's attachments in `MediaAttachments`.
pub async fn add_to_playback_info<D: Data>(
    state: &AppState<D>,
    info: &mut PlaybackInfoResponse,
) -> Result<(), ApiError> {
    for source in &mut info.media_sources {
        let Ok(id) = Uuid::parse_str(&source.id) else {
            continue;
        };
        let found = state.data.media_streams().list_attachments(id).await?;
        source.media_attachments = found
            .into_iter()
            .map(|a| {
                serde_json::json!({
                    "Codec": a.codec,
                    "CodecTag": null,
                    "Comment": null,
                    "Index": a.index,
                    "FileName": a.file_name,
                    "MimeType": a.mime_type,
                    "DeliveryUrl": format!("/Videos/{}/{}/Attachments/{}", id.simple(), id.simple(), a.index),
                })
            })
            .collect();
    }
    Ok(())
}

/// `GET /Videos/{videoId}/{mediaSourceId}/Attachments/{index}`: the file,
/// taken out of the container once and kept beside the image cache.
pub async fn get_attachment<D: Data>(
    State(state): State<AppState<D>>,
    auth: AuthenticatedUser,
    Path((item_id, media_source_id, index)): Path<(Uuid, String, i32)>,
) -> Result<Response, ApiError> {
    super::access::require_item_access(&state, auth.user_id, item_id).await?;
    let file = super::versions::source_item(&state, item_id, Some(&media_source_id)).await?;
    let attachment = state
        .data
        .media_streams()
        .list_attachments(file)
        .await?
        .into_iter()
        .find(|a| a.index == index)
        .ok_or(ApiError::NotFound)?;
    let item = state
        .data
        .media_items()
        .find_by_id(file)
        .await?
        .ok_or(ApiError::NotFound)?;
    let path = item.path.clone().ok_or(ApiError::NotFound)?;
    // Named by the file's tag too, so a changed file is read again.
    let tag = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        item.etag.unwrap_or_default().hash(&mut h);
        format!("{:016x}", h.finish())
    };
    let out = state
        .image_cache_dir
        .join("attachments")
        .join(format!("{}-{index}-{tag}", file.simple()));
    if !tokio::fs::try_exists(&out).await.unwrap_or(false) {
        rustyfin_media::attachments::extract(
            &state.transcode_manager.ffmpeg_path,
            std::path::Path::new(&path),
            index,
            &out,
        )
        .await
        .map_err(|e| ApiError::Internal(format!("{e:#}")))?;
    }
    let bytes = tokio::fs::read(&out)
        .await
        .map_err(|e| ApiError::Internal(format!("attachment cache: {e}")))?;
    let mime = attachment
        .mime_type
        .unwrap_or_else(|| "application/octet-stream".to_string());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=31536000")
        .body(Body::from(bytes))
        .map_err(|e| ApiError::Internal(e.to_string()))
}
