use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use rustyfin_models::data::{Data, LibraryStore, MediaItemStore, UserStore};

use crate::auth::middleware::{AdminUser, AuthenticatedUser};
use crate::dto::{
    CastReceiverApplication, DashboardStats, EndPointInfo, LogFileInfo, PublicSystemInfo,
    StartupConfiguration, SystemInfo,
};

use crate::error::ApiError;
use crate::router::AppState;

/// Check if startup wizard is considered complete (any libraries exist).
async fn is_wizard_complete<D: Data>(state: &AppState<D>) -> bool {
    state
        .data
        .libraries()
        .list_all()
        .await
        .map(|libs| !libs.is_empty())
        .unwrap_or(false)
}

/// `GET /System/Info/Public` — No auth required. Server discovery endpoint.
pub async fn get_public_info<D: Data>(State(state): State<AppState<D>>) -> Json<PublicSystemInfo> {
    let wizard_complete = is_wizard_complete(&state).await;
    Json(PublicSystemInfo {
        local_address: state.base_url.clone(),
        server_name: state.server_name.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        product_name: "Rustyfin".to_string(),
        id: state.server_id.clone(),
        startup_wizard_completed: wizard_complete,
        operating_system: std::env::consts::OS.to_string(),
    })
}

/// `GET /System/Info` — Requires auth.
pub async fn get_info<D: Data>(
    State(state): State<AppState<D>>,
    _auth: AuthenticatedUser,
) -> Json<SystemInfo> {
    let wizard_complete = is_wizard_complete(&state).await;
    Json(SystemInfo {
        local_address: state.base_url.clone(),
        server_name: state.server_name.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        product_name: "Rustyfin".to_string(),
        id: state.server_id.clone(),
        startup_wizard_completed: wizard_complete,
        operating_system: std::env::consts::OS.to_string(),
        operating_system_display_name: format!(
            "{} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
        has_pending_restart: false,
        is_shutting_down: false,
        has_update_available: false,
        supports_library_monitor: true,
        can_self_restart: false,
        can_launch_web_browser: false,
        web_socket_port_number: state.port,
        program_data_path: String::new(),
        items_by_name_path: String::new(),
        cache_path: String::new(),
        log_path: String::new(),
        internal_metadata_path: String::new(),
        transcoding_temp_path: String::new(),
        completed_installations: Vec::new(),
        web_path: String::new(),
        cast_receiver_applications: vec![
            CastReceiverApplication {
                id: "F007D354".to_string(),
                name: "Stable".to_string(),
            },
            CastReceiverApplication {
                id: "6F511C87".to_string(),
                name: "Unstable".to_string(),
            },
        ],
        encoder_location: "System".to_string(),
        system_architecture: match std::env::consts::ARCH {
            "x86_64" => "X64",
            "aarch64" => "Arm64",
            other => other,
        }
        .to_string(),
    })
}

/// `GET /System/Endpoint` — Where the caller is. Every request arrives through the
/// forward-auth proxy, so nobody is local and everybody is in the
/// network.
pub async fn get_endpoint(_auth: AuthenticatedUser) -> Json<EndPointInfo> {
    Json(EndPointInfo {
        is_local: false,
        is_in_network: true,
    })
}

/// `GET /System/Ping` and `POST /System/Ping` — No auth required.
///
/// Jellyfin answers with a JSON string, so the body is quoted.
pub async fn ping<D: Data>(State(state): State<AppState<D>>) -> impl IntoResponse {
    (StatusCode::OK, Json(state.server_name.clone()))
}

/// The startup wizard's user.
#[derive(serde::Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct StartupUser {
    pub name: Option<String>,
    pub password: Option<String>,
}

/// `GET /Startup/User` and `/Startup/FirstUser`: the first user made. Jellyfin
/// also sends that user's password hash; Rustyfin has no passwords (Tailscale
/// signs users in), so `Password` is null. Admins only: setup is long done.
pub async fn get_startup_user<D: Data>(
    State(state): State<AppState<D>>,
    _admin: AdminUser,
) -> Result<Json<StartupUser>, ApiError> {
    let first = state
        .data
        .users()
        .list_all()
        .await?
        .into_iter()
        .min_by_key(|u| u.created_at);
    Ok(Json(StartupUser {
        name: first.map(|u| u.username),
        password: None,
    }))
}

/// `GET /Startup/Configuration` — Check if startup wizard is complete.
pub async fn get_startup_config<D: Data>(
    State(state): State<AppState<D>>,
) -> Json<StartupConfiguration> {
    let wizard_complete = is_wizard_complete(&state).await;
    Json(StartupConfiguration {
        startup_wizard_completed: wizard_complete,
        ui_culture: "en-US".to_string(),
        metadata_country_code: "US".to_string(),
        preferred_metadata_language: "en".to_string(),
    })
}

/// `POST /Startup/Complete` — Mark startup as complete (no-op, library presence is the check).
pub async fn complete_startup() -> StatusCode {
    StatusCode::NO_CONTENT
}

/// `GET /System/Stats` — Dashboard statistics (admin only).
pub async fn get_stats<D: Data>(
    State(state): State<AppState<D>>,
    _admin: AdminUser,
) -> Result<Json<DashboardStats>, ApiError> {
    let library_stats = state.data.libraries().stats().await?;
    let library_rows = state.data.libraries().list_all().await?;
    let health = crate::health::system_health(&state, &library_rows).await;
    let library_count = library_stats.len() as i64;
    let user_count = state.data.users().count().await?;
    let item_count = state.data.media_items().count_all().await?;

    Ok(Json(DashboardStats {
        library_count,
        user_count,
        item_count,
        libraries: library_stats
            .into_iter()
            .map(|l| crate::dto::LibraryStats {
                id: l.id,
                name: l.name,
                collection_type: l.library_type,
                item_count: l.item_count,
                last_scanned: l.last_scanned_at,
                last_scan_duration_ms: l.last_scan_duration_ms,
                linked: l.linked,
            })
            .collect(),
        health: Some(health),
    }))
}

/// `POST /System/Shutdown` — Stop the server gracefully (admin only).
///
/// Answers 204 and then asks the server binary to drain in-flight requests and
/// exit. Whatever supervises the process (the kubelet, systemd) decides whether it
/// comes back.
pub async fn shutdown<D: Data>(State(state): State<AppState<D>>, _admin: AdminUser) -> StatusCode {
    tracing::warn!("Shutdown requested through POST /System/Shutdown");
    state.shutdown.notify_one();
    StatusCode::NO_CONTENT
}

/// `POST /System/Restart` — Restart the server (admin only).
///
/// Rustyfin cannot re-execute itself, so this is a graceful exit and relies on the
/// supervisor to start it again, which is how it is deployed. The effect is the
/// same as [`shutdown`].
pub async fn restart<D: Data>(State(state): State<AppState<D>>, _admin: AdminUser) -> StatusCode {
    tracing::warn!("Restart requested through POST /System/Restart");
    state.shutdown.notify_one();
    StatusCode::NO_CONTENT
}

/// `GET /System/Logs` — List log files (admin only).
///
/// Rustyfin writes its logs to stdout, where the container runtime collects them,
/// so there are no files to list.
pub async fn get_logs(_admin: AdminUser) -> Json<Vec<LogFileInfo>> {
    Json(Vec::new())
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct LogFileQuery {
    pub name: Option<String>,
}

/// `GET /System/Logs/Log?name=` — Read one log file (admin only).
///
/// A missing `name` is a 400. Since there are no log files, every name is a 404,
/// including ones with path separators or `..`: the name is never used to open a
/// file.
pub async fn get_log_file(
    _admin: AdminUser,
    Query(query): Query<LogFileQuery>,
) -> Result<StatusCode, ApiError> {
    match query.name.as_deref().map(str::trim) {
        None | Some("") => Err(ApiError::BadRequest("name is required".to_string())),
        Some(_) => Err(ApiError::NotFound),
    }
}

/// A folder and the space of the file system it is on (Jellyfin 10.11's
/// `FolderStorageDto`).
fn folder_storage(path: &std::path::Path) -> serde_json::Value {
    let (free, used) = rustyfin_media::disk::space(path).unwrap_or((0, 0));
    serde_json::json!({
        "Path": path.display().to_string(),
        "FreeSpace": free,
        "UsedSpace": used,
        "StorageType": null,
        "DeviceId": null,
    })
}

/// `GET /System/Info/Storage` (Jellyfin 10.11's dashboard): the space of the
/// server's folders and of each library's. Administrators only. Rustyfin has
/// no program data, web or log folder of its own on disk: those name the
/// working folder.
pub async fn get_storage<D: Data>(
    State(state): State<AppState<D>>,
    _admin: AdminUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let here = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
    let libraries: Vec<serde_json::Value> = state
        .data
        .libraries()
        .list_all()
        .await?
        .into_iter()
        .map(|lib| {
            serde_json::json!({
                "Id": lib.id.simple().to_string(),
                "Name": lib.name,
                "Folders": lib
                    .paths
                    .iter()
                    .map(|p| folder_storage(std::path::Path::new(p)))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let images = folder_storage(&state.image_cache_dir);
    Ok(Json(serde_json::json!({
        "ProgramDataFolder": folder_storage(&here),
        "WebFolder": folder_storage(&here),
        "ImageCacheFolder": images.clone(),
        "CacheFolder": images.clone(),
        "LogFolder": folder_storage(&here),
        "InternalMetadataFolder": images,
        "TranscodingTempFolder": folder_storage(&state.transcode_manager.temp_base),
        "Libraries": libraries,
    })))
}
