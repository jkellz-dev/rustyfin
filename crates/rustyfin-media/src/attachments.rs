//! Taking a file a container carries (a font) out of it with ffmpeg.

use std::path::Path;

use anyhow::{Context, bail};

/// Write attachment `index` of `source` to `out` (through `out.part`, so a
/// failed run leaves nothing half written).
pub async fn extract(ffmpeg: &str, source: &Path, index: i32, out: &Path) -> anyhow::Result<()> {
    if let Some(dir) = out.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .with_context(|| format!("cannot make {}", dir.display()))?;
    }
    let tmp = out.with_extension("part");
    let _ = tokio::fs::remove_file(&tmp).await;
    // ffmpeg reports an error for the empty output even when the dump
    // worked: the file being there is what counts.
    let _ = tokio::process::Command::new(ffmpeg)
        .args(["-v", "error", "-y"])
        .arg(format!("-dump_attachment:{index}"))
        .arg(&tmp)
        .arg("-i")
        .arg(source)
        .args(["-t", "0", "-f", "null", "-"])
        .kill_on_drop(true)
        .status()
        .await
        .with_context(|| format!("cannot run {ffmpeg}"))?;
    if !tokio::fs::try_exists(&tmp).await.unwrap_or(false) {
        bail!(
            "ffmpeg took no attachment {index} out of {}",
            source.display()
        );
    }
    tokio::fs::rename(&tmp, out)
        .await
        .with_context(|| format!("cannot keep {}", out.display()))?;
    Ok(())
}
