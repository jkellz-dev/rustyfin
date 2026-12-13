use rustyfin_models::data::*;

use super::{IntoData, PgCatalog};
use crate::repo::catalog as repo;

impl CatalogStore for PgCatalog {
    async fn changes(
        &self,
        libraries: Option<&[uuid::Uuid]>,
        since: Option<&str>,
        after: Option<&(String, uuid::Uuid)>,
        limit: i64,
    ) -> DataResult<CatalogPage> {
        repo::changes(&self.pool, libraries, since, after, limit)
            .await
            .data()
    }

    async fn cursor_expired(&self, feed: &str, since: &str) -> DataResult<bool> {
        repo::cursor_expired(&self.pool, feed, since).await.data()
    }

    async fn prune_removals(&self, days: u32) -> DataResult<(u64, u64)> {
        repo::prune_removals(&self.pool, days).await.data()
    }
}
