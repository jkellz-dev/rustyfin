//! A font taken out of a video's container: written whole, nothing left when
//! ffmpeg takes nothing out. ffmpeg is replaced by a script (the build
//! machine has none).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustyfin-attach-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A fake ffmpeg that writes `FONT <index>` to the path after
/// `-dump_attachment:<index>`, or nothing when `works` is false.
fn fake_ffmpeg(dir: &Path, works: bool) -> String {
    let script = dir.join("ffmpeg");
    let body = if works {
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in -dump_attachment:*) i=${1#-dump_attachment:}; shift; echo \"FONT $i\" > \"$1\";; esac; shift; done\nexit 1\n"
    } else {
        "#!/bin/sh\nexit 1\n"
    };
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script.display().to_string()
}

#[tokio::test]
async fn a_font_is_taken_out_whole() {
    let d = dir("ok");
    let out = d.join("cache/font-3");
    rustyfin_media::attachments::extract(&fake_ffmpeg(&d, true), Path::new("/v.mkv"), 3, &out)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "FONT 3\n");
    assert!(!out.with_extension("part").exists());
    std::fs::remove_dir_all(&d).unwrap();
}

#[tokio::test]
async fn nothing_taken_out_is_an_error_and_leaves_nothing() {
    let d = dir("bad");
    let out = d.join("cache/font-3");
    let got =
        rustyfin_media::attachments::extract(&fake_ffmpeg(&d, false), Path::new("/v.mkv"), 3, &out)
            .await;
    assert!(got.is_err());
    assert!(!out.exists());
    std::fs::remove_dir_all(&d).unwrap();
}
