//! Blurhash and size of every local image file, read in the background
//! (Jellyfin computes them when it stores an image; clients show the
//! blurhash while a picture loads and Finamp keys downloads by it).

use rustyfin_models::data::{Data, ImageStore};

/// Images read per database round.
const BATCH: i64 = 200;
/// Files read at once. Two: a full-size poster decodes to tens of MB.
const AT_ONCE: usize = 2;

/// Read every image file that has no blurhash yet. Returns how many were
/// read (unreadable ones included: they are marked and not tried again).
pub async fn fill<D: Data>(data: &D) -> u64 {
    use futures_util::StreamExt;
    let mut done = 0;
    loop {
        let batch = match data.images().without_details(BATCH).await {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => break,
            Err(e) => {
                tracing::warn!("Image blurhashes: {e}");
                break;
            }
        };
        let n = batch.len() as u64;
        let read: Vec<_> = futures_util::stream::iter(batch)
            .map(|(id, path)| async move {
                let found = tokio::task::spawn_blocking(move || {
                    rustyfin_media::blurhash::of_file(std::path::Path::new(&path))
                })
                .await
                .ok()
                .flatten();
                (id, found)
            })
            .buffer_unordered(AT_ONCE)
            .collect()
            .await;
        for (id, found) in read {
            let details = found.map(|(hash, w, h)| {
                (
                    hash,
                    i32::try_from(w).unwrap_or(i32::MAX),
                    i32::try_from(h).unwrap_or(i32::MAX),
                )
            });
            if let Err(e) = data.images().set_details(id, details).await {
                tracing::warn!("Image blurhashes: {e}");
                return done;
            }
        }
        done += n;
        give_back_memory();
    }
    if done > 0 {
        tracing::info!("Read the blurhash and size of {done} images");
    }
    done
}

/// Hand freed memory back to the system. Each decoded picture is a large
/// allocation glibc keeps in its arenas once freed: the first pass over
/// 206,000 images left the server holding 6.9 GiB (2026-12-14).
fn give_back_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only releases free heap pages; it takes no pointers.
    unsafe {
        libc::malloc_trim(0);
    }
}
