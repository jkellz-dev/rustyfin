//! The server: what the `rustyfin-server` binary puts together, shared with
//! the tests so they run the same composition.
//!
//! [`app`] mounts the API routers (Rustyfin's own, `rustyfin-api`, and
//! Jellyfin's, `rustyfin-jellyfin`); around every route the server applies
//! what is the same for both: [`metrics`] (counting and timing requests,
//! and the `/metrics` listener), [`request_log`], [`telemetry`] (logs and
//! traces) and [`cors`].

pub mod cors;
pub mod metrics;
pub mod request_log;
pub mod telemetry;

use axum::Router;
use rustyfin_models::data::Data;

/// What the server does to every API route: counts and times it, and logs
/// it at debug level.
pub fn observe(router: Router) -> Router {
    router
        .route_layer(axum::middleware::from_fn(metrics::track_requests))
        .layer(axum::middleware::from_fn(request_log::log_request))
}

/// The API: Rustyfin's own routes (`rustyfin-api`) for the paths that are
/// theirs, the Jellyfin routes for the rest; each route observed
/// ([`observe`]).
pub fn app<D: Data>(
    jellyfin: rustyfin_jellyfin::router::AppState<D>,
    api: rustyfin_api::state::ApiState<D>,
) -> Router {
    let api = rustyfin_api::router::build_router(api, observe);
    rustyfin_jellyfin::router::build_router(jellyfin, observe)
        .layer(axum::middleware::from_fn_with_state(api, to_own_api))
}

/// Middleware in front of the Jellyfin routes: a request for Rustyfin's own
/// API goes there instead.
async fn to_own_api(
    axum::extract::State(api): axum::extract::State<Router>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use tower::ServiceExt;
    if rustyfin_api::paths::owns(req.uri().path()) {
        return match api.oneshot(req).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
    }
    next.run(req).await
}

/// The paths [`notifications_app`] serves, as written (matched in any case).
const NOTIFICATION_PATHS: &[&str] = &[
    "/api/v1/webhooks/media",
    "/Library/Media/Updated",
    "/Library/Movies/Added",
    "/Library/Movies/Updated",
    "/Library/Series/Added",
    "/Library/Series/Updated",
];

/// The notifications port (`[notifications] listen`): only the routes
/// programs use to say files changed, each signed in by an API key. No
/// proxy's word is taken here and no other route answers, so programs in
/// the same network can be let reach this port and never the user port,
/// where a trusted proxy's headers name the user (owner, 2026-11-28).
pub fn notifications_app<D: Data>(
    jellyfin: rustyfin_jellyfin::router::AppState<D>,
    api: rustyfin_api::state::ApiState<D>,
) -> Router {
    use axum::routing::post;
    use rustyfin_jellyfin::routes::webhooks as library;
    let jellyfin_routes = Router::new()
        .route(
            "/Library/Media/Updated",
            post(library::post_updated_media::<D>),
        )
        .route(
            "/Library/Movies/Added",
            post(library::post_updated_movies::<D>),
        )
        .route(
            "/Library/Movies/Updated",
            post(library::post_updated_movies::<D>),
        )
        .route(
            "/Library/Series/Added",
            post(library::post_updated_series::<D>),
        )
        .route(
            "/Library/Series/Updated",
            post(library::post_updated_series::<D>),
        )
        .with_state(jellyfin)
        .layer(axum::middleware::from_fn(
            rustyfin_jellyfin::query_case::normalize_query_keys,
        ));
    let own = Router::new()
        .route(
            "/api/v1/webhooks/media",
            post(rustyfin_api::routes::webhooks::media::<D>),
        )
        .with_state(api);
    let routes = observe(jellyfin_routes.merge(own));
    Router::new().fallback_service(
        tower::ServiceBuilder::new()
            .layer(axum::middleware::from_fn(notification_path_case))
            .service(routes),
    )
}

/// A notification path in any case becomes the one the router knows.
async fn notification_path_case(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path();
    if let Some(known) = NOTIFICATION_PATHS
        .iter()
        .find(|p| p.eq_ignore_ascii_case(path) && **p != path)
    {
        let with_query = match req.uri().query() {
            Some(q) => format!("{known}?{q}"),
            None => (*known).to_string(),
        };
        if let Ok(uri) = with_query.parse() {
            *req.uri_mut() = uri;
        }
    }
    next.run(req).await
}
