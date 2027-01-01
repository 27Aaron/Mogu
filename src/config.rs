use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::SystemTime;

use rusqlite::{Connection, params};

use crate::{error::Result, model::PlatformId};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS platform_config (platform TEXT PRIMARY KEY, parse_proxy TEXT, download_proxy TEXT, cookie TEXT, updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')));";
const UPSERT: &str = "INSERT OR REPLACE INTO platform_config (platform, parse_proxy, download_proxy, cookie, updated_at) VALUES (?1, ?2, ?3, ?4, strftime('%s', 'now'))";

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

type Rows = Arc<[PlatformConfig; PlatformId::ALL.len()]>;
type Stamp = (u64, Option<SystemTime>);

fn cache() -> &'static RwLock<Vec<(PathBuf, Stamp, Rows)>> {
    static C: OnceLock<RwLock<Vec<(PathBuf, Stamp, Rows)>>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(Vec::new()))
}
fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

pub struct ConfigStore {
    path: PathBuf,
    rows: RwLock<Rows>,
}

impl ConfigStore {
    pub fn open_default() -> Result<Self> {
        Self::open(&default_db_path())
    }
    pub fn open(path: &Path) -> Result<Self> {
        let cur = stamp(path);
        if let Some(st) = &cur
            && let Ok(g) = cache().read()
            && let Some((_, _, r)) = g.iter().find(|(p, s, _)| p == path && s == st)
        {
            return Ok(Self {
                path: path.into(),
                rows: RwLock::new(Arc::clone(r)),
            });
        }
        let conn = Connection::open(path)?;
        if cur.is_none() {
            conn.execute_batch(SCHEMA)?;
            #[cfg(unix)]
            if let Ok(m) = std::fs::metadata(path) {
                let mut p = m.permissions();
                std::os::unix::fs::PermissionsExt::set_mode(&mut p, 0o600);
                let _ = std::fs::set_permissions(path, p);
            }
        }
        let rows: Rows = Arc::new(read_all(&conn)?);
        drop(conn);
        put_cache(path, &rows);
        Ok(Self {
            path: path.into(),
            rows: RwLock::new(rows),
        })
    }
    pub fn get(&self, p: PlatformId) -> Result<PlatformConfig> {
        Ok(self
            .rows
            .read()
            .map(|r| r[p.index()].clone())
            .unwrap_or_default())
    }
    pub fn rows(&self, ps: &[PlatformId]) -> Result<Vec<(PlatformId, PlatformConfig)>> {
        let g = self.rows.read().unwrap_or_else(|e| e.into_inner());
        Ok(ps.iter().map(|&p| (p, g[p.index()].clone())).collect())
    }
    pub fn set_proxy(&self, p: PlatformId, proxy: &str, t: ProxyTarget) -> Result<()> {
        let v = Some(proxy.trim().to_owned());
        self.save(p, |c| {
            if t != ProxyTarget::Download {
                c.parse_proxy = v.clone();
            }
            if t != ProxyTarget::Parse {
                c.download_proxy = v;
            }
            true
        })?;
        Ok(())
    }
    pub fn clear_proxy(&self, p: PlatformId, t: ProxyTarget) -> Result<bool> {
        self.save(p, |c| {
            (t != ProxyTarget::Download && c.parse_proxy.take().is_some())
                | (t != ProxyTarget::Parse && c.download_proxy.take().is_some())
        })
    }
    pub fn set_cookie(&self, p: PlatformId, ck: &str) -> Result<()> {
        self.save(p, |c| {
            c.cookie = Some(ck.to_owned());
            true
        })?;
        Ok(())
    }
    pub fn clear_cookie(&self, p: PlatformId) -> Result<bool> {
        self.save(p, |c| c.cookie.take().is_some())
    }
    fn save(&self, id: PlatformId, f: impl FnOnce(&mut PlatformConfig) -> bool) -> Result<bool> {
        let conn = Connection::open(&self.path)?;
        let mut rows = read_all(&conn)?;
        let r = &mut rows[id.index()];
        if !f(r) {
            return Ok(false);
        }
        let exec = || match (&r.parse_proxy, &r.download_proxy, &r.cookie) {
            (None, None, None) => conn.execute(
                "DELETE FROM platform_config WHERE platform = ?1",
                params![id.as_str()],
            ),
            (pp, dp, ck) => conn.execute(UPSERT, params![id.as_str(), pp, dp, ck]),
        };
        if let Err(e) = exec() {
            if !no_table(&e) {
                return Err(e.into());
            }
            conn.execute_batch(SCHEMA)?;
            exec()?;
        }
        drop(conn);
        let next: Rows = Arc::new(rows);
        if let Ok(mut g) = self.rows.write() {
            *g = Arc::clone(&next);
        }
        put_cache(&self.path, &next);
        Ok(true)
    }
}

fn read_all(conn: &Connection) -> Result<[PlatformConfig; PlatformId::ALL.len()]> {
    let mut rows: [PlatformConfig; PlatformId::ALL.len()] = Default::default();
    let sql = "SELECT platform, parse_proxy, download_proxy, cookie FROM platform_config";
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(e) if no_table(&e) => return Ok(rows),
        Err(e) => return Err(e.into()),
    };
    for item in stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            PlatformConfig {
                parse_proxy: r.get(1)?,
                download_proxy: r.get(2)?,
                cookie: r.get(3)?,
            },
        ))
    })? {
        let (name, cfg) = item?;
        if let Some(id) = PlatformId::parse(&name) {
            rows[id.index()] = cfg;
        }
    }
    Ok(rows)
}

fn put_cache(path: &Path, rows: &Rows) {
    if let Some(st) = stamp(path)
        && let Ok(mut g) = cache().write()
    {
        g.retain(|(p, ..)| p != path);
        if g.len() >= 16 {
            g.clear();
        }
        g.push((path.into(), st, Arc::clone(rows)));
    }
}
pub fn default_db_path() -> PathBuf {
    std::env::var_os("PRISM_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| "prism.db".into())
}
pub fn load_default_for(platform: Option<PlatformId>) -> Result<PlatformConfig> {
    match (platform, default_db_path()) {
        (Some(p), path) if path.exists() => ConfigStore::open(&path)?.get(p),
        _ => Ok(PlatformConfig::default()),
    }
}
fn no_table(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(_, Some(m)) if m.contains("no such table"))
}
pub fn normalize_cookie(raw: &str) -> String {
    crate::cookie::normalize_cookie(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stores_and_clears_platform_settings() {
        let dir = tempfile::tempdir().unwrap();
        let s = ConfigStore::open(&dir.path().join("prism.db")).unwrap();
        let wb = PlatformId::Weibo;
        assert_eq!(s.get(wb).unwrap(), PlatformConfig::default());
        s.set_proxy(wb, "http://127.0.0.1:7890", ProxyTarget::All)
            .unwrap();
        s.set_proxy(wb, "http://127.0.0.1:7891", ProxyTarget::Download)
            .unwrap();
        s.set_cookie(wb, "SUB=abc").unwrap();
        let c = s.get(wb).unwrap();
        assert_eq!(
            (
                c.parse_proxy.as_deref(),
                c.download_proxy.as_deref(),
                c.cookie.as_deref()
            ),
            (
                Some("http://127.0.0.1:7890"),
                Some("http://127.0.0.1:7891"),
                Some("SUB=abc")
            )
        );
        assert!(s.clear_proxy(wb, ProxyTarget::Parse).unwrap());
        assert!(s.clear_cookie(wb).unwrap() && s.clear_proxy(wb, ProxyTarget::All).unwrap());
        assert_eq!(s.get(wb).unwrap(), PlatformConfig::default());
    }
}
