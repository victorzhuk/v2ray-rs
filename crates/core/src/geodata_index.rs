use std::collections::HashSet;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use prost::Message;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::fs::atomic_write;
use crate::geodata::GeodataError;
use crate::models::BackendType;
use crate::persistence::AppPaths;

#[derive(Debug, Error)]
pub enum GeodataIndexError {
    #[error("protobuf decode failed: {0}")]
    ProtoDecode(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("geodata: {0}")]
    Geodata(#[from] GeodataError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeodataIndex {
    pub geoip_tags: Vec<String>,
    pub geosite_tags: Vec<String>,
    pub last_refresh: Option<DateTime<Utc>>,
    pub tag_counts: (usize, usize),
}

impl GeodataIndex {
    pub fn new(geoip_tags: Vec<String>, geosite_tags: Vec<String>) -> Self {
        let tag_counts = (geoip_tags.len(), geosite_tags.len());
        Self {
            geoip_tags,
            geosite_tags,
            last_refresh: Some(Utc::now()),
            tag_counts,
        }
    }
}

#[derive(Debug)]
pub struct GeodataIndexManager {
    index_dir: PathBuf,
}

impl GeodataIndexManager {
    pub fn new(paths: &AppPaths) -> Self {
        Self {
            index_dir: paths.geodata_index_dir(),
        }
    }

    pub(crate) fn new_from_index_dir(index_dir: &Path) -> Self {
        Self {
            index_dir: index_dir.to_path_buf(),
        }
    }

    pub fn index_path(&self, backend: BackendType) -> PathBuf {
        let filename = match backend {
            BackendType::V2ray => "v2ray_index.json",
            BackendType::Xray => "xray_index.json",
            BackendType::SingBox => "singbox_index.json",
        };
        self.index_dir.join(filename)
    }

    pub fn load_index(
        &self,
        backend: BackendType,
    ) -> Result<Option<GeodataIndex>, GeodataIndexError> {
        let path = self.index_path(backend);
        if !path.exists() {
            return Ok(None);
        }
        let contents = std::fs::read_to_string(&path)?;
        let index: GeodataIndex = serde_json::from_str(&contents)?;
        Ok(Some(index))
    }

    pub fn save_index(
        &self,
        backend: BackendType,
        index: &GeodataIndex,
    ) -> Result<(), GeodataIndexError> {
        let path = self.index_path(backend);
        let json = serde_json::to_string_pretty(index)?;
        let dir = path.parent().ok_or_else(|| {
            GeodataIndexError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "index path has no parent",
            ))
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(dir)?;
            let meta = std::fs::symlink_metadata(dir)?;
            if !meta.file_type().is_dir() {
                return Err(GeodataIndexError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "geodata index directory must not be a symlink",
                )));
            }
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir)?;

        atomic_write(&path, json.as_bytes()).map_err(GeodataIndexError::Io)?;
        Ok(())
    }

    pub fn build_index(
        &self,
        backend: BackendType,
        geoip_path: &Path,
        geosite_path: &Path,
    ) -> Result<GeodataIndex, GeodataIndexError> {
        let geoip_tags = parse_v2ray_geoip_dat(geoip_path)?;
        let geosite_tags = parse_v2ray_geosite_dat(geosite_path)?;

        let index = GeodataIndex::new(geoip_tags, geosite_tags);
        self.save_index(backend, &index)?;
        Ok(index)
    }

    pub fn build_singbox_index(
        &self,
        rule_sets_dir: &Path,
    ) -> Result<GeodataIndex, GeodataIndexError> {
        let (geoip_tags, geosite_tags) = enumerate_singbox_rule_sets(rule_sets_dir)?;
        let index = GeodataIndex::new(geoip_tags, geosite_tags);
        self.save_index(BackendType::SingBox, &index)?;
        Ok(index)
    }
}

pub(crate) fn parse_v2ray_geoip_dat(path: &Path) -> Result<Vec<String>, GeodataIndexError> {
    let bytes = std::fs::read(path)?;
    let list = v2ray_geoip::GeoIpList::decode(bytes.as_slice())
        .map_err(|e: prost::DecodeError| GeodataIndexError::ProtoDecode(e.to_string()))?;

    let tags: HashSet<String> = list.entry.into_iter().map(|e| e.country_code).collect();
    let mut sorted: Vec<String> = tags.into_iter().collect();
    sorted.sort();
    Ok(sorted)
}

pub(crate) fn parse_v2ray_geosite_dat(path: &Path) -> Result<Vec<String>, GeodataIndexError> {
    let bytes = std::fs::read(path)?;
    let list = v2ray_geosite::GeoSiteList::decode(bytes.as_slice())
        .map_err(|e: prost::DecodeError| GeodataIndexError::ProtoDecode(e.to_string()))?;

    let tags: HashSet<String> = list.entry.into_iter().map(|e| e.country_code).collect();
    let mut sorted: Vec<String> = tags.into_iter().collect();
    sorted.sort();
    Ok(sorted)
}

fn enumerate_singbox_rule_sets(
    dir: &Path,
) -> Result<(Vec<String>, Vec<String>), GeodataIndexError> {
    let mut geoip_tags = Vec::new();
    let mut geosite_tags = Vec::new();

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(stem) = name.strip_suffix(".srs") else {
            continue;
        };
        if let Some(tag) = stem.strip_prefix("geoip-") {
            geoip_tags.push(tag.to_string());
        } else if let Some(tag) = stem.strip_prefix("geosite-") {
            geosite_tags.push(tag.to_string());
        }
    }

    geoip_tags.sort();
    geoip_tags.dedup();
    geosite_tags.sort();
    geosite_tags.dedup();

    Ok((geoip_tags, geosite_tags))
}

pub(crate) mod v2ray_geoip {
    include!(concat!(env!("OUT_DIR"), "/v2ray_geoip.rs"));
}

pub(crate) mod v2ray_geosite {
    include!(concat!(env!("OUT_DIR"), "/v2ray_geosite.rs"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::AppProfile;
    use tempfile::TempDir;

    fn test_index_manager() -> (TempDir, GeodataIndexManager) {
        let tmp = TempDir::new().unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let manager = GeodataIndexManager::new(&paths);
        (tmp, manager)
    }

    #[test]
    fn test_index_lives_under_cache_dir() {
        let (_tmp, manager) = test_index_manager();
        let path = manager.index_path(BackendType::Xray);

        assert_eq!(
            path,
            manager.index_dir.join("xray_index.json"),
            "index path must be rooted at the configured index directory"
        );
        assert!(
            path.to_string_lossy().contains("cache/geodata-index"),
            "default index directory must be cache_dir/geodata-index: {path:?}"
        );
    }

    #[test]
    fn test_index_path_v2ray() {
        let (_tmp, manager) = test_index_manager();
        let path = manager.index_path(BackendType::V2ray);
        assert!(path.ends_with("v2ray_index.json"));
    }

    #[test]
    fn test_index_path_xray() {
        let (_tmp, manager) = test_index_manager();
        let path = manager.index_path(BackendType::Xray);
        assert!(path.ends_with("xray_index.json"));
    }

    #[test]
    fn test_index_path_singbox() {
        let (_tmp, manager) = test_index_manager();
        let path = manager.index_path(BackendType::SingBox);
        assert!(path.ends_with("singbox_index.json"));
    }

    #[test]
    fn test_save_and_load_index() {
        let (_tmp, manager) = test_index_manager();
        let index = GeodataIndex::new(
            vec!["US".to_string(), "CN".to_string()],
            vec!["google".to_string(), "netflix".to_string()],
        );

        manager.save_index(BackendType::V2ray, &index).unwrap();
        let loaded = manager.load_index(BackendType::V2ray).unwrap().unwrap();

        assert_eq!(index.geoip_tags, loaded.geoip_tags);
        assert_eq!(index.geosite_tags, loaded.geosite_tags);
        assert_eq!(index.tag_counts, loaded.tag_counts);
    }

    #[test]
    fn test_load_index_missing() {
        let (_tmp, manager) = test_index_manager();
        let loaded = manager.load_index(BackendType::Xray).unwrap();
        assert!(loaded.is_none());
    }

    #[test]
    fn test_geodata_index_new() {
        let geoip_tags = vec!["US".to_string(), "CN".to_string(), "RU".to_string()];
        let geosite_tags = vec!["google".to_string(), "netflix".to_string()];
        let index = GeodataIndex::new(geoip_tags.clone(), geosite_tags.clone());

        assert_eq!(index.geoip_tags, geoip_tags);
        assert_eq!(index.geosite_tags, geosite_tags);
        assert_eq!(index.tag_counts, (3, 2));
        assert!(index.last_refresh.is_some());
    }

    #[test]
    fn test_geodata_index_serialization() {
        let index = GeodataIndex::new(vec!["US".to_string()], vec!["category-a".to_string()]);

        let json = serde_json::to_string(&index).unwrap();
        let deserialized: GeodataIndex = serde_json::from_str(&json).unwrap();

        assert_eq!(index.geoip_tags, deserialized.geoip_tags);
        assert_eq!(index.geosite_tags, deserialized.geosite_tags);
        assert_eq!(index.tag_counts, deserialized.tag_counts);
    }

    #[test]
    fn test_enumerate_singbox_rule_sets() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join("geoip-us.srs"), b"fake").unwrap();
        std::fs::write(tmp.path().join("geoip-cn.srs"), b"fake").unwrap();
        std::fs::write(tmp.path().join("geosite-google.srs"), b"fake").unwrap();
        std::fs::write(tmp.path().join("not-a-ruleset.txt"), b"ignore me").unwrap();

        let (geoip_tags, geosite_tags) = enumerate_singbox_rule_sets(tmp.path()).unwrap();

        assert_eq!(geoip_tags, vec!["cn", "us"]);
        assert_eq!(geosite_tags, vec!["google"]);
    }

    #[test]
    fn test_build_singbox_index_from_rule_sets_dir() {
        let (_tmp, manager) = test_index_manager();
        let rule_sets_dir = TempDir::new().unwrap();
        std::fs::write(rule_sets_dir.path().join("geoip-ru.srs"), b"fake").unwrap();

        let index = manager.build_singbox_index(rule_sets_dir.path()).unwrap();

        assert_eq!(index.geoip_tags, vec!["ru"]);
        assert!(index.geosite_tags.is_empty());
        assert_eq!(
            manager
                .load_index(BackendType::SingBox)
                .unwrap()
                .unwrap()
                .geoip_tags,
            vec!["ru"]
        );
    }
}
