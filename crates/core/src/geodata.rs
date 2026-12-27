use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::fs::atomic_write;
#[cfg(feature = "geodata-fetch")]
use crate::geodata_index::GeodataIndex;
use crate::geodata_index::GeodataIndexManager;
use crate::models::BackendType;
use crate::persistence::AppPaths;

#[cfg(feature = "geodata-fetch")]
const GEODATA_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(feature = "geodata-fetch")]
const MAX_GEODATA_SIZE: u64 = 100 * 1024 * 1024; // 100 MB

#[cfg(feature = "geodata-fetch")]
const GEOIP_RULESET_URL: &str = "https://raw.githubusercontent.com/SagerNet/sing-geoip/rule-set";
#[cfg(feature = "geodata-fetch")]
const GEOSITE_RULESET_URL: &str =
    "https://raw.githubusercontent.com/SagerNet/sing-geosite/rule-set";

#[derive(Debug, Error)]
pub enum GeodataError {
    #[error("download failed: {url}: {reason}")]
    Download { url: String, reason: String },
    #[error("invalid rule-set tag: {0}")]
    InvalidRuleSetTag(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("metadata: {0}")]
    Json(#[from] serde_json::Error),
}

#[cfg(feature = "geodata-fetch")]
fn invalid_download(reason: &str) -> GeodataError {
    GeodataError::Download {
        url: String::new(),
        reason: reason.to_string(),
    }
}

#[cfg(feature = "geodata-fetch")]
pub(crate) fn validate_geoip_dat(path: &Path) -> Result<Vec<String>, GeodataError> {
    let tags = crate::geodata_index::parse_v2ray_geoip_dat(path)
        .map_err(|_| invalid_download("response is not a valid geoip.dat"))?;
    if tags.is_empty() {
        return Err(invalid_download("response is not a valid geoip.dat"));
    }
    Ok(tags)
}

#[cfg(feature = "geodata-fetch")]
pub(crate) fn validate_geosite_dat(path: &Path) -> Result<Vec<String>, GeodataError> {
    let tags = crate::geodata_index::parse_v2ray_geosite_dat(path)
        .map_err(|_| invalid_download("response is not a valid geosite.dat"))?;
    if tags.is_empty() {
        return Err(invalid_download("response is not a valid geosite.dat"));
    }
    Ok(tags)
}

#[cfg(feature = "geodata-fetch")]
pub(crate) fn validate_rule_set(head: &[u8]) -> Result<(), GeodataError> {
    if head.len() >= 4 && &head[..3] == b"SRS" {
        Ok(())
    } else {
        Err(invalid_download(
            "response is not a valid sing-box rule-set",
        ))
    }
}

/// Rule-set tags become both cache filenames and URL path segments. Accept
/// `[a-z0-9][a-z0-9_!-]*` after ASCII lowercasing, and return that canonical
/// form so path and URL never disagree. `.` and `/` stay rejected so a tag
/// cannot escape the cache directory or the URL prefix.
pub fn canonical_rule_set_tag(full_tag: &str) -> Option<String> {
    if !full_tag.is_ascii() {
        return None;
    }
    let canonical = full_tag.to_ascii_lowercase();
    let mut chars = canonical.chars();
    let first = chars.next()?;
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return None;
    }
    chars
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '!')
        .then_some(canonical)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeodataMetadata {
    pub last_check: DateTime<Utc>,
    pub geoip_version: Option<String>,
    pub geosite_version: Option<String>,
}

#[derive(Debug, Clone)]
pub struct GeodataDownload {
    pub url: String,
    pub filename: String,
}

#[derive(Debug)]
pub struct GeodataManager {
    geodata_dir: PathBuf,
    index_dir: PathBuf,
    metadata_path: PathBuf,
}

impl GeodataManager {
    pub fn new(paths: &AppPaths) -> Self {
        let geodata_dir = paths.geodata_dir();
        let metadata_path = geodata_dir.join("metadata.json");
        Self {
            geodata_dir,
            index_dir: paths.geodata_index_dir(),
            metadata_path,
        }
    }

    pub fn ensure_dir(&self) -> Result<(), GeodataError> {
        ensure_dir_0700(&self.geodata_dir)?;
        ensure_dir_0700(&self.rule_sets_dir())?;
        Ok(())
    }

    pub fn geodata_dir(&self) -> &Path {
        &self.geodata_dir
    }

    pub fn rule_sets_dir(&self) -> PathBuf {
        self.geodata_dir.join("rule-sets")
    }

    pub fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    pub fn rule_set_path(&self, full_tag: &str) -> Result<PathBuf, GeodataError> {
        let canonical = canonical_rule_set_tag(full_tag)
            .ok_or_else(|| GeodataError::InvalidRuleSetTag(full_tag.to_string()))?;
        Ok(self.rule_sets_dir().join(format!("{canonical}.srs")))
    }

    pub fn has_rule_set(&self, full_tag: &str) -> bool {
        self.rule_set_path(full_tag).is_ok_and(|path| path.exists())
    }

    pub fn geoip_path(&self) -> PathBuf {
        self.geodata_dir.join("geoip.dat")
    }

    pub fn geosite_path(&self) -> PathBuf {
        self.geodata_dir.join("geosite.dat")
    }

    pub fn has_geodata(&self) -> bool {
        self.geoip_path().exists() && self.geosite_path().exists()
    }

    pub fn load_metadata(&self) -> Result<Option<GeodataMetadata>, GeodataError> {
        if !self.metadata_path.exists() {
            return Ok(None);
        }
        let contents = std::fs::read_to_string(&self.metadata_path)?;
        let metadata: GeodataMetadata = serde_json::from_str(&contents)?;
        Ok(Some(metadata))
    }

    pub fn save_metadata(&self, metadata: &GeodataMetadata) -> Result<(), GeodataError> {
        self.ensure_dir()?;
        let json = serde_json::to_string_pretty(metadata)?;
        atomic_write(&self.metadata_path, json.as_bytes()).map_err(GeodataError::Io)?;
        Ok(())
    }

    pub fn needs_update(&self, interval: Duration) -> bool {
        match self.load_metadata() {
            Ok(Some(metadata)) => {
                let elapsed = Utc::now()
                    .signed_duration_since(metadata.last_check)
                    .num_seconds();
                let interval_secs = i64::try_from(interval.as_secs()).unwrap_or(i64::MAX);
                elapsed >= interval_secs
            }
            Ok(None) => true,
            Err(e) => {
                log::warn!("failed to load geodata metadata, assuming update needed: {e}");
                true
            }
        }
    }

    pub fn download_urls() -> Vec<GeodataDownload> {
        vec![
            GeodataDownload {
                url: "https://github.com/v2fly/geoip/releases/latest/download/geoip.dat".into(),
                filename: "geoip.dat".into(),
            },
            GeodataDownload {
                url: "https://github.com/v2fly/domain-list-community/releases/latest/download/dlc.dat".into(),
                filename: "geosite.dat".into(),
            },
        ]
    }

    pub fn reindex(&self, backend: BackendType) -> Result<(), GeodataError> {
        let index_manager = GeodataIndexManager::new_from_index_dir(&self.index_dir);

        match backend {
            BackendType::V2ray | BackendType::Xray => {
                let geoip_path = self.geoip_path();
                let geosite_path = self.geosite_path();

                if !geoip_path.exists() || !geosite_path.exists() {
                    return Err(GeodataError::Io(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "geodata files not found",
                    )));
                }

                index_manager
                    .build_index(backend, &geoip_path, &geosite_path)
                    .map_err(|e| GeodataError::Io(std::io::Error::other(e.to_string())))?;
            }
            BackendType::SingBox => {
                index_manager
                    .build_singbox_index(&self.rule_sets_dir())
                    .map_err(|e| GeodataError::Io(std::io::Error::other(e.to_string())))?;
            }
        }

        Ok(())
    }
}

fn ensure_dir_0700(path: &Path) -> Result<(), GeodataError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(path)?;
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.file_type().is_dir() {
            return Err(GeodataError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "geodata directory must not be a symlink",
            )));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(path)?;
    Ok(())
}

#[cfg(feature = "geodata-fetch")]
fn rule_set_url(full_tag: &str) -> Option<String> {
    let canonical = canonical_rule_set_tag(full_tag)?;
    if canonical.starts_with("geoip-") {
        Some(format!("{GEOIP_RULESET_URL}/{canonical}.srs"))
    } else if canonical.starts_with("geosite-") {
        Some(format!("{GEOSITE_RULESET_URL}/{canonical}.srs"))
    } else {
        None
    }
}

#[cfg(feature = "geodata-fetch")]
pub fn check_and_download(
    manager: &GeodataManager,
    interval: Duration,
) -> Result<Option<GeodataMetadata>, GeodataError> {
    if manager.has_geodata() && !manager.needs_update(interval) {
        return Ok(None);
    }
    download_geodata(manager).map(Some)
}

#[cfg(feature = "geodata-fetch")]
use std::io::{Read, Write};

#[cfg(feature = "geodata-fetch")]
const MAX_REDIRECTS: usize = 5;

#[cfg(feature = "geodata-fetch")]
fn build_client() -> Result<reqwest::blocking::Client, GeodataError> {
    reqwest::blocking::Client::builder()
        .timeout(GEODATA_DOWNLOAD_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(
            |attempt| match redirect_verdict(attempt.url(), attempt.previous().len()) {
                Ok(()) => attempt.follow(),
                Err(reason) => attempt.error(reason),
            },
        ))
        .build()
        .map_err(|e| GeodataError::Download {
            url: String::new(),
            reason: e.to_string(),
        })
}

#[cfg(feature = "geodata-fetch")]
fn redirect_verdict(next: &reqwest::Url, hops: usize) -> Result<(), &'static str> {
    if hops >= MAX_REDIRECTS {
        return Err("too many redirects");
    }
    if next.scheme() != "https" {
        return Err("refusing non-HTTPS geodata redirect");
    }
    let Some(host) = next.host_str().filter(|h| !h.is_empty()) else {
        return Err("refusing geodata redirect without host");
    };
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if literal.parse::<std::net::IpAddr>().is_ok() {
        return Err("refusing geodata redirect to IP literal");
    }
    let host_lc = host.to_ascii_lowercase();
    let is_github = host_lc == "github.com"
        || (host_lc.len() > ".githubusercontent.com".len()
            && host_lc.ends_with(".githubusercontent.com"));
    if !is_github {
        return Err("refusing geodata redirect outside GitHub hosts");
    }
    Ok(())
}

#[cfg(feature = "geodata-fetch")]
fn copy_up_to<R: Read, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    max: u64,
) -> std::io::Result<u64> {
    std::io::copy(&mut reader.take(max.saturating_add(1)), writer)
}

#[cfg(feature = "geodata-fetch")]
fn persist_response(
    mut response: reqwest::blocking::Response,
    dir: &Path,
    url: &str,
) -> Result<tempfile::NamedTempFile, GeodataError> {
    if let Some(len) = response.content_length()
        && len > MAX_GEODATA_SIZE
    {
        return Err(GeodataError::Download {
            url: url.to_string(),
            reason: format!("response too large (max {MAX_GEODATA_SIZE})"),
        });
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(GeodataError::Io)?;
    let copied = copy_up_to(&mut response, tmp.as_file_mut(), MAX_GEODATA_SIZE).map_err(|e| {
        GeodataError::Download {
            url: url.to_string(),
            reason: e.to_string(),
        }
    })?;
    if copied > MAX_GEODATA_SIZE {
        return Err(GeodataError::Download {
            url: url.to_string(),
            reason: format!("response too large (max {MAX_GEODATA_SIZE})"),
        });
    }
    tmp.as_file().sync_all().map_err(GeodataError::Io)?;
    Ok(tmp)
}

#[cfg(feature = "geodata-fetch")]
fn with_download_url(err: GeodataError, url: &str) -> GeodataError {
    match err {
        GeodataError::Download { reason, .. } => GeodataError::Download {
            url: url.to_string(),
            reason,
        },
        other => other,
    }
}

#[cfg(feature = "geodata-fetch")]
fn publish_geodata(
    manager: &GeodataManager,
    geoip: tempfile::NamedTempFile,
    geosite: tempfile::NamedTempFile,
    geoip_url: &str,
    geosite_url: &str,
) -> Result<(), GeodataError> {
    let geoip_tags =
        validate_geoip_dat(geoip.path()).map_err(|e| with_download_url(e, geoip_url))?;
    let geosite_tags =
        validate_geosite_dat(geosite.path()).map_err(|e| with_download_url(e, geosite_url))?;

    geoip
        .persist(manager.geoip_path())
        .map_err(|e| GeodataError::Io(e.error))?;
    geosite
        .persist(manager.geosite_path())
        .map_err(|e| GeodataError::Io(e.error))?;

    let index_manager = GeodataIndexManager::new_from_index_dir(manager.index_dir());
    let index = GeodataIndex::new(geoip_tags, geosite_tags);
    for backend in [BackendType::V2ray, BackendType::Xray] {
        index_manager
            .save_index(backend, &index)
            .map_err(|e| GeodataError::Io(std::io::Error::other(e.to_string())))?;
    }
    Ok(())
}

#[cfg(feature = "geodata-fetch")]
fn publish_rule_sets(
    manager: &GeodataManager,
    staged: Vec<(String, tempfile::NamedTempFile)>,
) -> Result<(), GeodataError> {
    let mut validated: Vec<(PathBuf, tempfile::NamedTempFile)> = Vec::with_capacity(staged.len());
    for (tag, tmp) in staged {
        let target = manager.rule_set_path(&tag)?;
        let mut file = tmp.reopen().map_err(GeodataError::Io)?;
        let mut head = [0u8; 4];
        let mut read = 0;
        while read < head.len() {
            let n = file.read(&mut head[read..]).map_err(GeodataError::Io)?;
            if n == 0 {
                break;
            }
            read += n;
        }
        validate_rule_set(&head[..read])?;
        validated.push((target, tmp));
    }
    for (target, tmp) in validated {
        tmp.persist(&target)
            .map_err(|e| GeodataError::Io(e.error))?;
    }
    manager.reindex(BackendType::SingBox)?;
    Ok(())
}

#[cfg(feature = "geodata-fetch")]
pub fn download_geodata(manager: &GeodataManager) -> Result<GeodataMetadata, GeodataError> {
    manager.ensure_dir()?;
    let client = build_client()?;

    let mut geoip: Option<(String, tempfile::NamedTempFile)> = None;
    let mut geosite: Option<(String, tempfile::NamedTempFile)> = None;

    for dl in GeodataManager::download_urls() {
        let target = manager.geodata_dir().join(&dl.filename);
        let response = client
            .get(&dl.url)
            .send()
            .map_err(|e| GeodataError::Download {
                url: dl.url.clone(),
                reason: e.to_string(),
            })?;

        if !response.status().is_success() {
            return Err(GeodataError::Download {
                url: dl.url,
                reason: format!("HTTP {}", response.status()),
            });
        }

        let dir = target.parent().ok_or_else(|| {
            GeodataError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "download target path has no parent",
            ))
        })?;
        let tmp = persist_response(response, dir, &dl.url)?;
        match dl.filename.as_str() {
            "geoip.dat" => geoip = Some((dl.url, tmp)),
            "geosite.dat" => geosite = Some((dl.url, tmp)),
            _ => {}
        }
    }

    let (Some((geoip_url, geoip)), Some((geosite_url, geosite))) = (geoip, geosite) else {
        return Err(GeodataError::Download {
            url: String::new(),
            reason: "missing geodata download".to_string(),
        });
    };
    publish_geodata(manager, geoip, geosite, &geoip_url, &geosite_url)?;

    let metadata = GeodataMetadata {
        last_check: chrono::Utc::now(),
        geoip_version: None,
        geosite_version: None,
    };
    manager.save_metadata(&metadata)?;
    Ok(metadata)
}

/// Fetches sing-box rule-sets not already cached locally, or every requested
/// rule-set when `force` is set. Scheduled and manual refreshes pass `force`,
/// since a cached `.srs` never expires on its own and would otherwise stay
/// frozen forever.
#[cfg(feature = "geodata-fetch")]
pub fn download_singbox_rule_sets(
    manager: &GeodataManager,
    tags: &[String],
    force: bool,
) -> Result<GeodataMetadata, GeodataError> {
    manager.ensure_dir()?;
    let _ = std::fs::remove_file(manager.geodata_dir().join("geoip.db"));
    let _ = std::fs::remove_file(manager.geodata_dir().join("geosite.db"));

    let client = build_client()?;
    let mut staged = Vec::new();

    for tag in rule_sets_to_fetch(manager, tags, force) {
        let Some(url) = rule_set_url(&tag) else {
            log::warn!("unrecognized sing-box rule-set tag, skipping: {tag}");
            continue;
        };

        let response = client
            .get(&url)
            .send()
            .map_err(|e| GeodataError::Download {
                url: url.clone(),
                reason: e.to_string(),
            })?;

        if !response.status().is_success() {
            return Err(GeodataError::Download {
                url,
                reason: format!("HTTP {}", response.status()),
            });
        }

        let tmp = persist_response(response, &manager.rule_sets_dir(), &url)?;
        let mut file = tmp.reopen().map_err(GeodataError::Io)?;
        let mut head = [0u8; 4];
        let mut read = 0;
        while read < head.len() {
            let n = file.read(&mut head[read..]).map_err(GeodataError::Io)?;
            if n == 0 {
                break;
            }
            read += n;
        }
        validate_rule_set(&head[..read]).map_err(|e| with_download_url(e, &url))?;
        staged.push((tag, tmp));
    }

    publish_rule_sets(manager, staged)?;

    let metadata = GeodataMetadata {
        last_check: chrono::Utc::now(),
        geoip_version: None,
        geosite_version: None,
    };
    manager.save_metadata(&metadata)?;
    Ok(metadata)
}

/// Requested tags that a download pass must fetch: only missing ones on
/// startup, all of them when the caller forces a refresh.
#[must_use]
pub fn rule_sets_to_fetch(manager: &GeodataManager, tags: &[String], force: bool) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for tag in tags {
        let Some(canonical) = canonical_rule_set_tag(tag) else {
            continue;
        };
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if force || !manager.has_rule_set(&canonical) {
            out.push(canonical);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::AppProfile;
    use tempfile::TempDir;

    fn test_manager() -> (TempDir, GeodataManager) {
        let tmp = TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let manager = GeodataManager::new(&paths);
        (tmp, manager)
    }

    #[test]
    fn test_metadata_save_load_roundtrip() {
        let (_tmp, manager) = test_manager();
        let metadata = GeodataMetadata {
            last_check: Utc::now(),
            geoip_version: Some("1.0".into()),
            geosite_version: Some("2.0".into()),
        };

        manager.save_metadata(&metadata).unwrap();
        let loaded = manager.load_metadata().unwrap().unwrap();

        assert_eq!(
            metadata.last_check.timestamp(),
            loaded.last_check.timestamp()
        );
        assert_eq!(metadata.geoip_version, loaded.geoip_version);
        assert_eq!(metadata.geosite_version, loaded.geosite_version);
    }

    #[test]
    fn test_load_metadata_missing_file() {
        let (_tmp, manager) = test_manager();
        let loaded = manager.load_metadata().unwrap();
        assert!(loaded.is_none());
    }

    #[test]
    fn test_needs_update_no_metadata() {
        let (_tmp, manager) = test_manager();
        assert!(manager.needs_update(Duration::from_secs(3600)));
    }

    #[test]
    fn test_needs_update_recent_check() {
        let (_tmp, manager) = test_manager();
        let metadata = GeodataMetadata {
            last_check: Utc::now(),
            geoip_version: None,
            geosite_version: None,
        };
        manager.save_metadata(&metadata).unwrap();

        assert!(!manager.needs_update(Duration::from_secs(3600)));
    }

    #[test]
    fn test_needs_update_old_check() {
        let (_tmp, manager) = test_manager();
        let old_time = Utc::now() - chrono::Duration::seconds(7200);
        let metadata = GeodataMetadata {
            last_check: old_time,
            geoip_version: None,
            geosite_version: None,
        };
        manager.save_metadata(&metadata).unwrap();

        assert!(manager.needs_update(Duration::from_secs(3600)));
    }

    #[test]
    fn test_has_geodata_missing_files() {
        let (_tmp, manager) = test_manager();
        assert!(!manager.has_geodata());
    }

    #[test]
    fn test_has_geodata_with_files() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();

        std::fs::write(manager.geoip_path(), b"test").unwrap();
        std::fs::write(manager.geosite_path(), b"test").unwrap();

        assert!(manager.has_geodata());
    }

    #[test]
    fn test_geoip_path() {
        let (_tmp, manager) = test_manager();
        assert!(manager.geoip_path().ends_with("geoip.dat"));
    }

    #[test]
    fn test_geosite_path() {
        let (_tmp, manager) = test_manager();
        assert!(manager.geosite_path().ends_with("geosite.dat"));
    }

    #[test]
    fn test_download_urls() {
        let urls = GeodataManager::download_urls();
        assert_eq!(urls.len(), 2);
        assert!(urls[0].url.contains("v2fly/geoip"));
        assert_eq!(urls[0].filename, "geoip.dat");
        assert!(urls[1].url.contains("domain-list-community"));
        assert_eq!(urls[1].filename, "geosite.dat");
    }

    #[test]
    fn test_rule_sets_dir() {
        let (_tmp, manager) = test_manager();
        assert!(manager.rule_sets_dir().ends_with("geodata/rule-sets"));
    }

    #[test]
    fn test_rule_set_path() {
        let (_tmp, manager) = test_manager();
        let path = manager.rule_set_path("geoip-ru").unwrap();
        assert!(path.ends_with("rule-sets/geoip-ru.srs"));
        let canonical = manager.rule_set_path("GEOIP-RU").unwrap();
        assert_eq!(canonical, path);
    }

    #[test]
    fn test_rule_set_path_rejects_traversal_and_invalid_tags() {
        let (_tmp, manager) = test_manager();
        for tag in [
            "../geoip-ru",
            "geoip/ru",
            "geoip\\ru",
            "geoip ru",
            "geoip-rü",
            "",
            "-geoip",
            "_geosite",
            ".hidden",
        ] {
            assert!(
                manager.rule_set_path(tag).is_err(),
                "invalid tag accepted: {tag:?}"
            );
            assert!(!manager.has_rule_set(tag), "invalid tag looked up: {tag:?}");
            assert!(
                canonical_rule_set_tag(tag).is_none(),
                "invalid tag canonicalized: {tag:?}"
            );
        }
        assert_eq!(
            canonical_rule_set_tag("geosite-category-ads-all").as_deref(),
            Some("geosite-category-ads-all")
        );
        assert_eq!(
            canonical_rule_set_tag("GeoIP_RU").as_deref(),
            Some("geoip_ru")
        );
    }

    #[test]
    fn test_has_rule_set() {
        let (_tmp, manager) = test_manager();
        assert!(!manager.has_rule_set("geoip-ru"));

        manager.ensure_dir().unwrap();
        std::fs::write(manager.rule_set_path("geoip-ru").unwrap(), b"test").unwrap();
        assert!(manager.has_rule_set("geoip-ru"));
    }

    #[test]
    fn test_rule_sets_to_fetch_respects_force() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();
        std::fs::write(manager.rule_set_path("geosite-google").unwrap(), b"cached").unwrap();

        let tags = vec!["geosite-google".to_string(), "geosite-openai".to_string()];

        assert_eq!(
            rule_sets_to_fetch(&manager, &tags, false),
            vec!["geosite-openai".to_string()]
        );
        assert_eq!(rule_sets_to_fetch(&manager, &tags, true), tags);
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn test_rule_set_url_geoip() {
        let url = rule_set_url("geoip-ru").unwrap();
        assert!(url.contains("SagerNet/sing-geoip"));
        assert!(url.ends_with("geoip-ru.srs"));
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn test_rule_set_url_geosite() {
        let url = rule_set_url("geosite-google").unwrap();
        assert!(url.contains("SagerNet/sing-geosite"));
        assert!(url.ends_with("geosite-google.srs"));
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn test_rule_set_url_unrecognized_tag() {
        assert!(rule_set_url("bogus-tag").is_none());
        assert!(rule_set_url("geoip-../evil").is_none());
        assert!(rule_set_url("geosite-bad/tag").is_none());
    }

    #[test]
    fn test_rule_sets_to_fetch_deduplicates_canonical_tags() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();
        let tags = vec![
            "geosite-Google".to_string(),
            "geosite-google".to_string(),
            "GEOIP-RU".to_string(),
            "bad/tag".to_string(),
        ];
        assert_eq!(
            rule_sets_to_fetch(&manager, &tags, true),
            vec!["geosite-google".to_string(), "geoip-ru".to_string()]
        );
    }

    #[test]
    fn test_needs_update_saturates_large_interval() {
        let (_tmp, manager) = test_manager();
        let metadata = GeodataMetadata {
            last_check: Utc::now(),
            geoip_version: None,
            geosite_version: None,
        };
        manager.save_metadata(&metadata).unwrap();
        assert!(!manager.needs_update(Duration::MAX));
    }

    #[test]
    fn test_ensure_dir_creates_directory() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();
        assert!(manager.geodata_dir().exists());
        assert!(manager.rule_sets_dir().exists());
    }

    #[test]
    fn test_reindex_singbox_builds_index_from_rule_sets() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();

        use crate::geodata_index::GeodataIndexManager;

        std::fs::write(manager.rule_set_path("geoip-us").unwrap(), b"fake").unwrap();
        std::fs::write(manager.rule_set_path("geosite-google").unwrap(), b"fake").unwrap();

        manager.reindex(BackendType::SingBox).unwrap();

        let index_manager = GeodataIndexManager::new_from_index_dir(manager.index_dir());
        let index = index_manager.load_index(BackendType::SingBox).unwrap();
        assert!(index.is_some());
        let index = index.unwrap();
        assert_eq!(index.geoip_tags, vec!["us"]);
        assert_eq!(index.geosite_tags, vec!["google"]);
    }

    #[test]
    fn test_reindex_missing_files_returns_error() {
        let (_tmp, manager) = test_manager();
        let result = manager.reindex(BackendType::V2ray);
        assert!(result.is_err());
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn publish_geodata_rejects_invalid_file_and_installs_nothing() {
        use crate::geodata_index::v2ray_geoip;
        use prost::Message;

        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();
        std::fs::write(manager.geoip_path(), b"old-geoip").unwrap();
        std::fs::write(manager.geosite_path(), b"old-geosite").unwrap();

        let mut list = v2ray_geoip::GeoIpList::default();
        list.entry.push(v2ray_geoip::GeoIp {
            country_code: "T1".into(),
            ..Default::default()
        });
        let mut encoded = Vec::new();
        list.encode(&mut encoded).unwrap();

        let geoip = tempfile::NamedTempFile::new_in(manager.geodata_dir()).unwrap();
        std::fs::write(geoip.path(), &encoded).unwrap();
        let geosite = tempfile::NamedTempFile::new_in(manager.geodata_dir()).unwrap();

        let result = publish_geodata(
            &manager,
            geoip,
            geosite,
            "https://example.com/geoip.dat",
            "https://example.com/geosite.dat",
        );

        assert!(matches!(result, Err(GeodataError::Download { .. })));
        assert_eq!(std::fs::read(manager.geoip_path()).unwrap(), b"old-geoip");
        assert_eq!(
            std::fs::read(manager.geosite_path()).unwrap(),
            b"old-geosite"
        );
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn publish_rule_sets_installs_only_validated_sets() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();

        let geoip = tempfile::NamedTempFile::new_in(manager.rule_sets_dir()).unwrap();
        std::fs::write(geoip.path(), b"SRS\x01").unwrap();
        let geosite = tempfile::NamedTempFile::new_in(manager.rule_sets_dir()).unwrap();
        std::fs::write(geosite.path(), b"SRS\x01").unwrap();
        let staged = vec![
            ("geoip-t1".to_string(), geoip),
            ("geosite-t1".to_string(), geosite),
        ];

        publish_rule_sets(&manager, staged).unwrap();

        assert!(manager.rule_set_path("geoip-t1").unwrap().exists());
        assert!(manager.rule_set_path("geosite-t1").unwrap().exists());
        let index = GeodataIndexManager::new_from_index_dir(manager.index_dir())
            .load_index(BackendType::SingBox)
            .unwrap()
            .unwrap();
        assert_eq!(index.geoip_tags, vec!["t1"]);
        assert_eq!(index.geosite_tags, vec!["t1"]);
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn publish_rule_sets_prevalidates_all_targets_before_persisting() {
        let (_tmp, manager) = test_manager();
        manager.ensure_dir().unwrap();

        let valid = tempfile::NamedTempFile::new_in(manager.rule_sets_dir()).unwrap();
        std::fs::write(valid.path(), b"SRS\x01").unwrap();
        let invalid = tempfile::NamedTempFile::new_in(manager.rule_sets_dir()).unwrap();
        std::fs::write(invalid.path(), b"SRS\x01").unwrap();
        let staged = vec![
            ("geoip-ok".to_string(), valid),
            ("geoip-../bad".to_string(), invalid),
        ];

        assert!(matches!(
            publish_rule_sets(&manager, staged),
            Err(GeodataError::InvalidRuleSetTag(_))
        ));
        assert!(!manager.rule_set_path("geoip-ok").unwrap().exists());
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn validate_rule_set_requires_srs_magic() {
        assert!(validate_rule_set(b"<htm").is_err());
        assert!(validate_rule_set(b"SRS\x01").is_ok());
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn copy_up_to_aborts_at_cap() {
        let mut reader = std::io::Cursor::new(vec![0u8; 512]);
        let mut sink = Vec::new();
        let copied = copy_up_to(&mut reader, &mut sink, 100).unwrap();
        assert_eq!(copied, 101);
        assert_eq!(sink.len(), 101);
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn copy_up_to_passes_small_body() {
        let mut reader = std::io::Cursor::new(vec![0u8; 50]);
        let mut sink = Vec::new();
        let copied = copy_up_to(&mut reader, &mut sink, 100).unwrap();
        assert_eq!(copied, 50);
        assert_eq!(sink.len(), 50);
    }

    #[cfg(feature = "geodata-fetch")]
    #[test]
    fn redirect_verdict_enforces_https_github_hosts_and_caps_hops() {
        let gh = reqwest::Url::parse("https://github.com/v2fly/geoip/releases").unwrap();
        let cdn = reqwest::Url::parse("https://objects.githubusercontent.com/file.dat").unwrap();
        let http = reqwest::Url::parse("http://objects.githubusercontent.com/file.dat").unwrap();
        let off_domain = reqwest::Url::parse("https://evil.example.com/geoip.dat").unwrap();
        let loopback = reqwest::Url::parse("https://127.0.0.1/geoip.dat").unwrap();
        let cgnat = reqwest::Url::parse("https://100.64.0.10/geoip.dat").unwrap();
        let ftp = reqwest::Url::parse("ftp://github.com/geoip.dat").unwrap();

        assert!(redirect_verdict(&gh, 0).is_ok());
        assert!(redirect_verdict(&cdn, 4).is_ok());
        assert!(redirect_verdict(&cdn, MAX_REDIRECTS).is_err());
        assert!(redirect_verdict(&http, 0).is_err());
        assert!(redirect_verdict(&off_domain, 0).is_err());
        assert!(redirect_verdict(&loopback, 0).is_err());
        assert!(redirect_verdict(&cgnat, 0).is_err());
        assert!(redirect_verdict(&ftp, 0).is_err());
    }
}
