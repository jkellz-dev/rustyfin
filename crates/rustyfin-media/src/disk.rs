//! Free and used space of the file system holding a folder.

use std::path::Path;

/// (free, used) bytes of the file system holding `path`, as a non-root user
/// sees it; `None` when it cannot be read (the path is gone, or not Unix).
pub fn space(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid NUL-terminated path and `s` a writable statvfs.
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        let block = s.f_frsize as u64;
        let total = s.f_blocks as u64 * block;
        let free = s.f_bavail as u64 * block;
        let used = total.saturating_sub(s.f_bfree as u64 * block);
        Some((free, used))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_temp_folder_has_some_space() {
        let (free, used) = super::space(&std::env::temp_dir()).expect("readable");
        assert!(free + used > 0);
        assert_eq!(super::space(std::path::Path::new("/no/such/folder")), None);
    }
}
