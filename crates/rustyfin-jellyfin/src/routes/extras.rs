//! A title's extras (roadmap 11j): `LocalTrailers`, `SpecialFeatures` and
//! theme videos, read from the extras the scan stored under it.

use crate::auth::middleware::AuthenticatedUser;
use crate::dto::{BaseItemDto, ThemeMediaResult};
use axum::{
    Json,
    extract::{Path, State},
};
use rustyfin_models::data::{Data, ImageStore, MediaItemStore};
use uuid::Uuid;

use super::items::{
    apply_images_to_dto, attach_user_data, group_images_by_item, media_item_to_dto,
};
use crate::error::{ApiError, DegradeExt};
use crate::router::AppState;

const SPECIAL_FEATURES: &[&str] = &[
    "BehindTheScenes",
    "DeletedScene",
    "Interview",
    "Scene",
    "Sample",
    "Short",
    "Featurette",
    "Clip",
    "Unknown",
];

/// An extra without a backdrop of its own names its title's
/// (`ParentBackdropItemId`/`ParentBackdropImageTags`, with their blurhashes),
/// as Jellyfin does: Plezy shows a trailer or featurette over the film's art.
async fn attach_owner_backdrops<D: Data>(
    state: &AppState<D>,
    owner: Uuid,
    dtos: &mut [BaseItemDto],
) {
    let owner_images = state
        .data
        .images()
        .list_by_items(&[owner])
        .await
        .or_log_default("images::list_by_items");
    let backdrops: Vec<_> = owner_images
        .iter()
        .filter(|img| img.image_type == "Backdrop")
        .collect();
    if backdrops.is_empty() {
        return;
    }
    for dto in dtos.iter_mut() {
        if dto
            .backdrop_image_tags
            .as_ref()
            .is_some_and(|t| !t.is_empty())
        {
            continue;
        }
        dto.parent_backdrop_item_id = Some(owner);
        let tags: Vec<String> = backdrops
            .iter()
            .map(|img| super::items::image_tag(img))
            .collect();
        let hashes = dto
            .image_blur_hashes
            .get_or_insert_with(std::collections::HashMap::new)
            .entry("Backdrop".to_string())
            .or_default();
        for (img, tag) in backdrops.iter().zip(&tags) {
            hashes.insert(tag.clone(), super::items::image_blurhash(img, tag));
        }
        dto.parent_backdrop_image_tags = Some(tags);
    }
}

async fn extras<D: Data>(
    state: &AppState<D>,
    auth: &AuthenticatedUser,
    owner: Uuid,
    types: &[&str],
) -> Result<Vec<BaseItemDto>, ApiError> {
    super::access::require_item_access(state, auth.user_id, owner).await?;
    let rows = state.data.media_items().list_extras(owner, types).await?;
    let mut dtos: Vec<BaseItemDto> = rows
        .iter()
        .map(|r| media_item_to_dto(r, &state.server_id))
        .collect();
    if !rows.is_empty() {
        let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        let found = state
            .data
            .images()
            .list_by_items(&ids)
            .await
            .or_log_default("images::list_by_items");
        let by_item = group_images_by_item(found);
        for dto in dtos.iter_mut() {
            if let Some(imgs) = by_item.get(&dto.id) {
                apply_images_to_dto(dto, imgs);
            }
        }
        attach_owner_backdrops(state, owner, &mut dtos).await;
        attach_user_data(&state.data, auth.user_id, &mut dtos).await;
        super::items::attach_media_sources_if_asked(
            &state.data,
            &Some("MediaSources".to_string()),
            &rows,
            &mut dtos,
            auth.is_administrator,
        )
        .await;
        // Like a single item in Jellyfin: chapters and trickplay even when
        // empty, and the path for administrators.
        for (dto, row) in dtos.iter_mut().zip(&rows) {
            dto.chapters.get_or_insert_with(Vec::new);
            dto.trickplay.get_or_insert_with(Default::default);
            if auth.is_administrator {
                dto.path = row.path.clone();
            }
        }
    }
    Ok(dtos)
}

/// `GET /Items/{itemId}/LocalTrailers`
pub async fn local_trailers<D: Data>(
    State(state): State<AppState<D>>,
    auth: AuthenticatedUser,
    Path(item_id): Path<Uuid>,
) -> Result<Json<Vec<BaseItemDto>>, ApiError> {
    Ok(Json(extras(&state, &auth, item_id, &["Trailer"]).await?))
}

/// `GET /Users/{userId}/Items/{itemId}/LocalTrailers` (older clients).
pub async fn local_trailers_legacy<D: Data>(
    state: State<AppState<D>>,
    auth: AuthenticatedUser,
    Path((_user_id, item_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<BaseItemDto>>, ApiError> {
    local_trailers(state, auth, Path(item_id)).await
}

/// `GET /Users/{userId}/Items/{itemId}/SpecialFeatures` (older clients).
pub async fn special_features_legacy<D: Data>(
    state: State<AppState<D>>,
    auth: AuthenticatedUser,
    Path((_user_id, item_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<BaseItemDto>>, ApiError> {
    special_features(state, auth, Path(item_id)).await
}

/// `GET /Items/{itemId}/SpecialFeatures`: every extra but trailers and theme media.
pub async fn special_features<D: Data>(
    State(state): State<AppState<D>>,
    auth: AuthenticatedUser,
    Path(item_id): Path<Uuid>,
) -> Result<Json<Vec<BaseItemDto>>, ApiError> {
    Ok(Json(
        extras(&state, &auth, item_id, SPECIAL_FEATURES).await?,
    ))
}

/// A title's theme songs (`theme.mp3`, the `theme-music` folder).
pub(crate) async fn theme_songs<D: Data>(
    state: &AppState<D>,
    auth: &AuthenticatedUser,
    item_id: Uuid,
) -> Result<ThemeMediaResult, ApiError> {
    let items = extras(state, auth, item_id, &["ThemeSong"]).await?;
    let mut result = ThemeMediaResult::empty(item_id);
    result.total_record_count = items.len() as i32;
    result.items = items;
    Ok(result)
}

/// The videos in a title's `backdrops` folder, for `ThemeVideos`/`ThemeMedia`.
pub(crate) async fn theme_videos<D: Data>(
    state: &AppState<D>,
    auth: &AuthenticatedUser,
    item_id: Uuid,
) -> Result<ThemeMediaResult, ApiError> {
    let items = extras(state, auth, item_id, &["ThemeVideo"]).await?;
    let mut result = ThemeMediaResult::empty(item_id);
    result.total_record_count = items.len() as i32;
    result.items = items;
    Ok(result)
}
