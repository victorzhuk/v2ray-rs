use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const MAX_UTF8_BYTES: u64 = 1024 * 1024;

pub fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

pub fn read_utf8_bounded(path: &Path) -> io::Result<String> {
    let file = open_regular(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_UTF8_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_UTF8_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds 1 MiB",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "file is not valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn rejects_oversize_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("oversize.txt");
        let oversized = vec![b'a'; MAX_UTF8_BYTES as usize + 1];
        std::fs::write(&path, &oversized).expect("write oversize");
        let err = read_utf8_bounded(&path).expect_err("oversize must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds"));
    }

    #[test]
    fn accepts_exact_limit_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("limit.txt");
        let data = vec![b'b'; MAX_UTF8_BYTES as usize];
        std::fs::write(&path, &data).expect("write limit");
        let text = read_utf8_bounded(&path).expect("limit accepted");
        assert_eq!(text.len() as u64, MAX_UTF8_BYTES);
    }

    #[test]
    fn rejects_non_regular_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sub = dir.path().join("subdir");
        std::fs::create_dir(&sub).expect("create dir");
        let err = open_regular(&sub).expect_err("directory must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("not a regular file"));
    }

    #[test]
    fn rejects_symlink() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.txt");
        std::fs::write(&target, "socks_port = 1080\n").expect("write target");
        let link = dir.path().join("link.txt");
        symlink(&target, &link).expect("create symlink");
        let err = open_regular(&link).expect_err("symlink must be rejected");
        assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
        let err = read_utf8_bounded(&link).expect_err("symlink read must fail");
        assert_eq!(err.raw_os_error(), Some(libc::ELOOP));
    }
}
