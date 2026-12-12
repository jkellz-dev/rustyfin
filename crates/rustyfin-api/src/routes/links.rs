//! The admin's view of linked servers (roadmap 16b): `GET /api/v1/links`,
//! `GET /api/v1/links/conflicts` and `POST /api/v1/links/{id}/sync`.
//! Administrators only.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use rustyfin_models::data::{Data, LinkStore};
use serde::Serialize;
use uuid::Uuid;

use crate::caller::Admin;
use crate::error::ApiError;
use crate::state::ApiState;

#[derive(Debug, Serialize)]
pub struct LinkInfo {
    #[serde(serialize_with = "crate::ids::simple")]
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub url: String,
    /// When the last sync that worked ended.
    pub last_sync_at: Option<DateTime<Utc>>,
    /// Why the last sync (or some of its libraries) failed.
    pub last_error: Option<String>,
    /// Since when its server is down (its titles are hidden); null while up.
    pub offline_since: Option<DateTime<Utc>>,
    pub syncing: bool,
    /// In the config file; a link taken out of it no longer syncs.
    pub configured: bool,
    /// Films and shows only this link brought (not merged into another).
    pub titles: i64,
    /// Copies of films and episodes it holds.
    pub copies: i64,
    /// How long the last sync took (since this server started).
    pub last_sync_ms: Option<u64>,
    /// The typical (median) time the friend's server took to answer a recent
    /// catalogue call, and the slowest.
    pub response_ms: Option<u64>,
    pub slowest_ms: Option<u64>,
    /// Syncs and requests that failed since this server started.
    pub failed_syncs: u64,
    pub failed_requests: u64,
}

/// `GET /api/v1/links`
pub async fn list<D: Data>(
    State(state): State<ApiState<D>>,
    _admin: Admin,
) -> Result<Json<Vec<LinkInfo>>, ApiError> {
    let rows = state.data.links().list().await?;
    let counts = state.data.links().counts().await?;
    let configured = state.links.ids().await;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let (titles, copies) = counts.get(&row.id).copied().unwrap_or((0, 0));
        let stats = state.links.stats(row.id).await.unwrap_or_default();
        out.push(LinkInfo {
            last_sync_ms: stats.last_sync_ms,
            response_ms: stats.response_ms,
            slowest_ms: stats.slowest_ms,
            failed_syncs: stats.failed_syncs,
            failed_requests: stats.failed_requests,
            syncing: state.links.is_syncing(row.id).await,
            configured: configured.contains(&row.id),
            id: row.id,
            name: row.name,
            kind: row.kind,
            url: row.url,
            last_sync_at: row.last_sync_at,
            last_error: row.last_error,
            offline_since: row.offline_since,
            titles,
            copies,
        });
    }
    Ok(Json(out))
}

/// `POST /api/v1/links/{id}/sync`: start a sync now; 204 at once.
pub async fn sync_now<D: Data>(
    State(state): State<ApiState<D>>,
    _admin: Admin,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if state.links.get(id).await.is_none() {
        return Err(ApiError::NotFound);
    }
    let links = state.links.clone();
    let data = state.data.clone();
    tokio::spawn(async move {
        let _ = links.sync(&data, id).await;
    });
    Ok(StatusCode::NO_CONTENT)
}

/// A title here that a friend's copy matched.
#[derive(Debug, Serialize)]
pub struct ConflictMatch {
    #[serde(serialize_with = "crate::ids::simple")]
    pub id: Uuid,
    pub name: String,
    pub year: Option<i32>,
    /// Its file or folder, so the admin can tell the titles apart.
    pub path: Option<String>,
}

/// A friend's film or show left unmerged: its provider ids match more than
/// one title here (roadmap 16b.4).
#[derive(Debug, Serialize)]
pub struct ConflictInfo {
    #[serde(serialize_with = "crate::ids::simple")]
    pub id: Uuid,
    pub link: String,
    pub item_type: String,
    pub name: String,
    pub year: Option<i32>,
    pub provider_ids: serde_json::Value,
    pub matches: Vec<ConflictMatch>,
}

/// `GET /api/v1/links/conflicts`
pub async fn conflicts<D: Data>(
    State(state): State<ApiState<D>>,
    _admin: Admin,
) -> Result<Json<Vec<ConflictInfo>>, ApiError> {
    let rows = state.data.links().conflicts().await?;
    Ok(Json(
        rows.into_iter()
            .map(|c| ConflictInfo {
                id: c.copy_id,
                link: c.link_name,
                item_type: c.item_type,
                name: c.name,
                year: c.production_year,
                provider_ids: c.external_ids.unwrap_or_else(|| serde_json::json!({})),
                matches: c
                    .matches
                    .into_iter()
                    .map(|(id, name, year, path)| ConflictMatch {
                        id,
                        name,
                        year,
                        path,
                    })
                    .collect(),
            })
            .collect(),
    ))
}
