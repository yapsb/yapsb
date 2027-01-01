//! Workspace identity and provider choice. Provider credentials stay outside
//! the workspace. Reading metadata never opens the provider or its credentials.
use crate::{blobs::BlobStore, transfer::check_id};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub const CONFIG_FILE: &str = "config.toml";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub library_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    storage: Provider,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
enum Provider {
    Local {
        path: PathBuf,
    },
    Rclone {
        remote: String,
        rclone_config: PathBuf,
    },
}

fn resolve(root: &Path, path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "empty provider path");
    if let Ok(rest) = path.strip_prefix("~") {
        return Ok(PathBuf::from(std::env::var_os("HOME").context("HOME required")?).join(rest));
    }
    Ok(root.join(path))
}

impl Config {
    pub fn local(id: &str) -> Result<Self> {
        check_id(id)?;
        Ok(Self {
            library_id: id.into(),
            name: None,
            storage: Provider::Local {
                path: "repo".into(),
            },
        })
    }

    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join(CONFIG_FILE);
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0 && meta.len() <= 65536,
            "expected a private, regular config.toml"
        );
        let text = fs::read_to_string(path)?;
        let config: Self =
            toml::from_str(&text).map_err(|_| anyhow::anyhow!("invalid config.toml"))?;
        check_id(&config.library_id)?;
        match &config.storage {
            Provider::Local { path } => ensure!(!path.as_os_str().is_empty(), "missing local path"),
            Provider::Rclone {
                remote,
                rclone_config,
            } => {
                crate::blobs::remote_root(remote)?;
                ensure!(
                    !rclone_config.as_os_str().is_empty(),
                    "missing rclone config path"
                );
            }
        }
        Ok(config)
    }

    pub fn write_new(&self, root: &Path) -> Result<()> {
        check_id(&self.library_id)?;
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        tmp.write_all(toml::to_string(self)?.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(root.join(CONFIG_FILE))
            .map_err(|e| e.error)?;
        File::open(root)?.sync_all()?;
        Ok(())
    }

    pub fn provider(&self) -> &'static str {
        match self.storage {
            Provider::Local { .. } => "local",
            Provider::Rclone { .. } => "rclone",
        }
    }

    /// Keep a sibling workspace's local repository cleanup out of the gap
    /// between checking a new reference and committing it.
    pub fn reference_lock(&self, root: &Path) -> Result<Option<File>> {
        let Provider::Local { path } = &self.storage else {
            return Ok(None);
        };
        let repo = resolve(root, path)?;
        crate::blobs::directory(&repo)?;
        if !repo.try_exists()? {
            return Ok(None);
        }
        let lock = File::open(repo)?;
        fs2::FileExt::try_lock_shared(&lock).context("repository is locked")?;
        Ok(Some(lock))
    }

    /// Bind the local baseline to the selected repository, without credentials.
    pub(crate) fn target_id(&self, root: &Path) -> Result<String> {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.provider());
        match &self.storage {
            Provider::Local { path } => {
                hash.update(resolve(root, path)?.as_os_str().as_encoded_bytes())
            }
            Provider::Rclone {
                remote,
                rclone_config,
            } => {
                hash.update(crate::blobs::remote_root(remote)?);
                hash.update([0]);
                hash.update(resolve(root, rclone_config)?.as_os_str().as_encoded_bytes());
            }
        }
        Ok(hex::encode(hash.finalize()))
    }

    /// Cache keys must not follow a workspace when its storage target changes.
    /// The caller supplies an existing canonical, private cache directory.
    pub fn thumbnail_scope(&self, root: &Path, cache: &Path) -> Result<String> {
        if let Provider::Local { path } = &self.storage {
            let repo = resolve(root, path)?.canonicalize()?;
            ensure!(!cache.starts_with(&repo) && !repo.starts_with(cache));
        }
        Ok(format!("{}:{}", self.library_id, self.target_id(root)?))
    }

    pub fn store(&self, root: &Path) -> Result<BlobStore> {
        match &self.storage {
            Provider::Local { path } => BlobStore::local(resolve(root, path)?),
            Provider::Rclone {
                remote,
                rclone_config,
            } => BlobStore::remote(remote, &resolve(root, rclone_config)?),
        }
    }
}
