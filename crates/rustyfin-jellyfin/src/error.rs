use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rustyfin_models::data::DataError;

/// API error type.
#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Not found")]
    NotFound,

    #[error("Unauthorized")]
    Unauthorized,

    #[error("Forbidden")]
    Forbidden,

    #[error("Bad request: {0}")]
    BadRequest(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    /// A data-layer failure (`rustyfin_models::data`).
    #[error("{0}")]
    Data(#[from] DataError),

    #[error("Internal error: {0}")]
    Internal(String),

    /// Something this request needs is down for now (a friend's server that
    /// does not answer): 503 with Retry-After, so clients try again rather
    /// than give up as on a 500 (roadmap 16b.6).
    #[error("Unavailable: {0}")]
    Unavailable(String),
}

impl From<rustyfin_services::ServiceError> for ApiError {
    fn from(e: rustyfin_services::ServiceError) -> Self {
        use rustyfin_services::ServiceError;
        match e {
            ServiceError::NotFound => ApiError::NotFound,
            ServiceError::Forbidden => ApiError::Forbidden,
            ServiceError::Conflict(why) => ApiError::Conflict(why),
            ServiceError::Invalid(why) => ApiError::BadRequest(why),
            ServiceError::Data(e) => ApiError::Data(e),
        }
    }
}

/// Lets a handler carry on without optional data (images, counts, people) when its
/// query fails, while saying so in the log.
///
/// This is for extras only. The data a route exists to return must use `?`, because
/// `.unwrap_or_default()` turns a database failure into an empty `200` that clients
/// cannot tell apart from a genuinely empty library.
pub trait DegradeExt<T> {
    fn or_log_default(self, what: &str) -> T;
}

impl<T: Default> DegradeExt<T> for Result<T, DataError> {
    fn or_log_default(self, what: &str) -> T {
        self.unwrap_or_else(|e| {
            tracing::warn!("{what} failed, continuing without it: {e}");
            T::default()
        })
    }
}

/// Jellyfin's 404 body: ASP.NET problem details (`type`, `title`, `status`,
/// `traceId`), sent as `application/json`. Clients read `status`/`title`.
fn not_found_body() -> Response {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let body = serde_json::json!({
        "type": "https://tools.ietf.org/html/rfc9110#section-15.5.5",
        "title": "Not Found",
        "status": 404,
        "traceId": format!("00-{}-{}-00", id, &id[..16]),
    });
    (
        StatusCode::NOT_FOUND,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        body.to_string(),
    )
        .into_response()
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            ApiError::NotFound => StatusCode::NOT_FOUND,
            ApiError::Unauthorized => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden => StatusCode::FORBIDDEN,
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            // A missing reference means the request named a row that does
            // not exist (e.g. user data for an unknown item), which Jellyfin
            // reports as 404 rather than a server error.
            ApiError::Data(DataError::MissingReference(_)) => StatusCode::NOT_FOUND,
            ApiError::Data(DataError::Unavailable(_)) => StatusCode::SERVICE_UNAVAILABLE,
            ApiError::Data(DataError::Other(_)) => StatusCode::INTERNAL_SERVER_ERROR,
            ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            ApiError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
        };

        // A missing image or an unknown id is the client's answer, not a fault:
        // clients ask for every image type of every item they show.
        if status.is_server_error() {
            tracing::error!("API error: {self}");
        } else {
            tracing::debug!("API error: {self}");
        }
        let mut response = if status == StatusCode::NOT_FOUND {
            not_found_body()
        } else {
            (status, self.to_string()).into_response()
        };
        if status == StatusCode::SERVICE_UNAVAILABLE {
            response
                .headers_mut()
                .insert(axum::http::header::RETRY_AFTER, 5u64.into());
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_errors_answer_as_jellyfin_does() {
        let status = |e| ApiError::Data(e).into_response().status();
        assert_eq!(
            status(DataError::MissingReference("fk".into())),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status(DataError::Unavailable("pool".into())),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status(DataError::Other("bad".into())),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn an_unreachable_friend_is_a_retry_later() {
        let response =
            ApiError::Unavailable("The linked server Alex is unreachable".into()).into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "5");
    }
}
