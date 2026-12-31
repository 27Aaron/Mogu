use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use crate::{error::Result, model::PlatformId};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformConfig {
    pub parse_proxy: Option<String>,
    pub download_proxy: Option<String>,
    pub cookie: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyTarget {
    Parse,
    Download,
    All,
}

pub struct ConfigStore {
    conn: Connection,
}

impl ConfigStore {
    pub fn open_default() -> Result<Self> {
        let path = std::env::var_os("PRISM_DB")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("prism.db"));
        Self::open(&path)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS platform_config (
                platform TEXT PRIMARY KEY,
                parse_proxy TEXT,
                download_proxy TEXT,
                cookie TEXT,
                updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
            );",
        )?;
        restrict_permissions(path);
        Ok(Self { conn })
    }

    pub fn get(&self, platform: PlatformId) -> Result<PlatformConfig> {
        let config = self
            .conn
            .query_row(
                "SELECT parse_proxy, download_proxy, cookie
                 FROM platform_config
                 WHERE platform = ?1",
                params![platform.as_str()],
                |row| {
                    Ok(PlatformConfig {
                        parse_proxy: row.get(0)?,
                        download_proxy: row.get(1)?,
                        cookie: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(config.unwrap_or_default())
    }

    pub fn set_proxy(&self, platform: PlatformId, proxy: &str, target: ProxyTarget) -> Result<()> {
        self.ensure_row(platform)?;
        let proxy = proxy.trim();
        match target {
            ProxyTarget::Parse => {
                self.conn.execute(
                    "UPDATE platform_config
                     SET parse_proxy = ?1, updated_at = strftime('%s', 'now')
                     WHERE platform = ?2",
                    params![proxy, platform.as_str()],
                )?;
            }
            ProxyTarget::Download => {
                self.conn.execute(
                    "UPDATE platform_config
                     SET download_proxy = ?1, updated_at = strftime('%s', 'now')
                     WHERE platform = ?2",
                    params![proxy, platform.as_str()],
                )?;
            }
            ProxyTarget::All => {
                self.conn.execute(
                    "UPDATE platform_config
                     SET parse_proxy = ?1, download_proxy = ?1, updated_at = strftime('%s', 'now')
                     WHERE platform = ?2",
                    params![proxy, platform.as_str()],
                )?;
            }
        }
        Ok(())
    }

    pub fn clear_proxy(&self, platform: PlatformId, target: ProxyTarget) -> Result<bool> {
        let changed = match target {
            ProxyTarget::Parse => self.conn.execute(
                "UPDATE platform_config
                 SET parse_proxy = NULL, updated_at = strftime('%s', 'now')
                 WHERE platform = ?1 AND parse_proxy IS NOT NULL",
                params![platform.as_str()],
            )?,
            ProxyTarget::Download => self.conn.execute(
                "UPDATE platform_config
                 SET download_proxy = NULL, updated_at = strftime('%s', 'now')
                 WHERE platform = ?1 AND download_proxy IS NOT NULL",
                params![platform.as_str()],
            )?,
            ProxyTarget::All => self.conn.execute(
                "UPDATE platform_config
                 SET parse_proxy = NULL, download_proxy = NULL, updated_at = strftime('%s', 'now')
                 WHERE platform = ?1 AND (parse_proxy IS NOT NULL OR download_proxy IS NOT NULL)",
                params![platform.as_str()],
            )?,
        };
        self.cleanup_if_empty(platform)?;
        Ok(changed > 0)
    }

    pub fn set_cookie(&self, platform: PlatformId, cookie: &str) -> Result<()> {
        self.ensure_row(platform)?;
        self.conn.execute(
            "UPDATE platform_config
             SET cookie = ?1, updated_at = strftime('%s', 'now')
             WHERE platform = ?2",
            params![cookie, platform.as_str()],
        )?;
        Ok(())
    }

    pub fn clear_cookie(&self, platform: PlatformId) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE platform_config
             SET cookie = NULL, updated_at = strftime('%s', 'now')
             WHERE platform = ?1 AND cookie IS NOT NULL",
            params![platform.as_str()],
        )?;
        self.cleanup_if_empty(platform)?;
        Ok(changed > 0)
    }

    pub fn rows(&self, platforms: &[PlatformId]) -> Result<Vec<(PlatformId, PlatformConfig)>> {
        let mut rows = Vec::with_capacity(platforms.len());
        for platform in platforms {
            rows.push((*platform, self.get(*platform)?));
        }
        Ok(rows)
    }

    fn ensure_row(&self, platform: PlatformId) -> Result<()> {
        self.conn.execute(
            "INSERT INTO platform_config (platform) VALUES (?1)
             ON CONFLICT(platform) DO NOTHING",
            params![platform.as_str()],
        )?;
        Ok(())
    }

    fn cleanup_if_empty(&self, platform: PlatformId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM platform_config
             WHERE platform = ?1
               AND parse_proxy IS NULL
               AND download_proxy IS NULL
               AND cookie IS NULL",
            params![platform.as_str()],
        )?;
        Ok(())
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o600);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

pub fn normalize_cookie(raw: &str) -> String {
    crate::platforms::weibo::api::normalize_cookie(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_clears_platform_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prism.db");
        let store = ConfigStore::open(&path).unwrap();

        assert_eq!(
            store.get(PlatformId::Weibo).unwrap(),
            PlatformConfig::default()
        );

        store
            .set_proxy(PlatformId::Weibo, "http://127.0.0.1:7890", ProxyTarget::All)
            .unwrap();
        store
            .set_proxy(
                PlatformId::Weibo,
                "http://127.0.0.1:7891",
                ProxyTarget::Download,
            )
            .unwrap();
        store.set_cookie(PlatformId::Weibo, "SUB=abc").unwrap();
        let config = store.get(PlatformId::Weibo).unwrap();
        assert_eq!(config.parse_proxy.as_deref(), Some("http://127.0.0.1:7890"));
        assert_eq!(
            config.download_proxy.as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(config.cookie.as_deref(), Some("SUB=abc"));

        assert!(
            store
                .clear_proxy(PlatformId::Weibo, ProxyTarget::Parse)
                .unwrap()
        );
        assert!(store.clear_cookie(PlatformId::Weibo).unwrap());
        assert!(
            store
                .clear_proxy(PlatformId::Weibo, ProxyTarget::All)
                .unwrap()
        );
        assert_eq!(
            store.get(PlatformId::Weibo).unwrap(),
            PlatformConfig::default()
        );
    }
}
