//! SQLite-backed persistent state (cookies, platform proxies, display locale)
//! and `Mogu` hub construction for the CLI.

use std::{
    collections::{BTreeMap, HashSet},
    env, fmt,
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use mogu::{
    Error, Locale, Mogu, MoguBuilder, PlatformId, Result, platform_auth_spec, validate_proxy_url,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use url::Url;

const ENV_FILE: &str = ".env";
const DEFAULT_DB_FILE: &str = "mogu.db";
const DB_ENV: &str = "MOGU_DB";
const LANG_ENV: &str = "MOGU_LANG";
const OUT_ENV: &str = "MOGU_OUT";
const PROXY_ENV: &str = "MOGU_PROXY";
const FFPROBE_ENV: &str = "MOGU_FFPROBE";
const YTDLP_ENV: &str = "MOGU_YTDLP";
const SCHEMA_VERSION: i64 = 1;
const LANG_SETTING_KEY: &str = "lang";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyTarget {
    Parse,
    Download,
    All,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct PlatformProxyConfig {
    pub parse_proxy: Option<String>,
    pub download_proxy: Option<String>,
}

impl fmt::Debug for PlatformProxyConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PlatformProxyConfig")
            .field("has_parse_proxy", &self.parse_proxy.is_some())
            .field("has_download_proxy", &self.download_proxy.is_some())
            .finish()
    }
}

/// Returns the active SQLite state database path (`MOGU_DB` or `./mogu.db`).
pub fn db_path() -> PathBuf {
    env::var_os(DB_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DB_FILE))
}

/// Loads allowlisted `MOGU_*` variables (plus `RUST_LOG`) from `./.env` without
/// overriding existing process environment variables.
pub fn load_dotenv() -> Result<()> {
    load_dotenv_file(Path::new(ENV_FILE))
}

fn is_allowed_dotenv_key(key: &str) -> bool {
    matches!(
        key,
        DB_ENV | LANG_ENV | OUT_ENV | PROXY_ENV | FFPROBE_ENV | YTDLP_ENV | "RUST_LOG"
    )
}

fn open_regular_env_file_if_present(path: &Path) -> io::Result<Option<std::fs::File>> {
    #[cfg(not(unix))]
    {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                mogu::t("cli.env.not_regular_file"),
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }

    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                mogu::t("cli.env.not_regular_file"),
            ));
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            mogu::t("cli.env.not_regular_file"),
        ));
    }
    Ok(Some(file))
}

fn parse_allowed_dotenv_entries(path: &Path) -> Result<Vec<(String, String)>> {
    let Some(file) = open_regular_env_file_if_present(path).map_err(|error| {
        Error::Config(mogu::tf(
            "cli.env.load_failed",
            &[
                ("path", &path.display().to_string()),
                ("detail", &error.to_string()),
            ],
        ))
    })?
    else {
        return Ok(Vec::new());
    };

    let mut entries = Vec::new();
    for item in dotenvy::from_read_iter(file) {
        let (key, value) = item.map_err(|_| {
            Error::Config(mogu::tf(
                "cli.env.load_failed",
                &[
                    ("path", &path.display().to_string()),
                    ("detail", mogu::t("cli.env.syntax_error")),
                ],
            ))
        })?;
        if is_allowed_dotenv_key(&key) {
            entries.push((key, value));
        }
    }
    Ok(entries)
}

fn load_dotenv_file(path: &Path) -> Result<()> {
    for (key, value) in parse_allowed_dotenv_entries(path)? {
        if env::var_os(&key).is_none() {
            // SAFETY: Called once at process startup in `main` before the Tokio
            // runtime or any worker threads are spawned.
            unsafe {
                env::set_var(&key, &value);
            }
        }
    }
    Ok(())
}

/// SQLite-backed persistent store for CLI cookies, proxies, and display locale.
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn default_store() -> Self {
        Self { path: db_path() }
    }

    #[cfg(test)]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn get_lang(&self) -> Result<Option<Locale>> {
        let Some(conn) = self.open_read()? else {
            return Ok(None);
        };
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![LANG_SETTING_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| self.db_read_error())?;
        raw.as_deref().map(parse_locale).transpose()
    }

    pub fn set_lang(&self, locale: Locale) -> Result<()> {
        let conn = self.open_write()?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![LANG_SETTING_KEY, locale.code()],
        )
        .map_err(|_| self.db_write_error())?;
        Ok(())
    }

    pub fn clear_lang(&self) -> Result<bool> {
        if !self.ensure_safe_db_path(false)? {
            return Ok(false);
        }
        let conn = self.open_write()?;
        let changed = conn
            .execute(
                "DELETE FROM settings WHERE key = ?1",
                params![LANG_SETTING_KEY],
            )
            .map_err(|_| self.db_write_error())?;
        Ok(changed > 0)
    }

    pub fn get_cookie(&self, platform: PlatformId) -> Result<Option<String>> {
        let Some(conn) = self.open_read()? else {
            return Ok(None);
        };
        let raw: Option<String> = conn
            .query_row(
                "SELECT cookie FROM platform_cookies WHERE platform = ?1",
                params![platform.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| self.db_read_error())?;
        Ok(raw.filter(|value| !value.trim().is_empty()))
    }

    pub fn load_cookie_platforms(&self) -> Result<HashSet<String>> {
        let Some(conn) = self.open_read()? else {
            return Ok(HashSet::new());
        };
        let mut stmt = conn
            .prepare("SELECT platform, cookie FROM platform_cookies")
            .map_err(|_| self.db_read_error())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| self.db_read_error())?;
        let mut set = HashSet::new();
        for row in rows {
            let (platform, cookie) = row.map_err(|_| self.db_read_error())?;
            if !cookie.trim().is_empty() {
                set.insert(platform);
            }
        }
        Ok(set)
    }

    pub fn set_cookie(&self, platform: PlatformId, cookie: &str) -> Result<()> {
        let conn = self.open_write()?;
        conn.execute(
            "INSERT INTO platform_cookies (platform, cookie, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(platform) DO UPDATE
             SET cookie = excluded.cookie, updated_at = excluded.updated_at",
            params![platform.as_str(), cookie, unix_timestamp()],
        )
        .map_err(|_| self.db_write_error())?;
        Ok(())
    }

    pub fn clear_cookie(&self, platform: PlatformId) -> Result<bool> {
        if !self.ensure_safe_db_path(false)? {
            return Ok(false);
        }
        let conn = self.open_write()?;
        let changed = conn
            .execute(
                "DELETE FROM platform_cookies WHERE platform = ?1",
                params![platform.as_str()],
            )
            .map_err(|_| self.db_write_error())?;
        Ok(changed > 0)
    }

    pub fn load_all_proxies(&self) -> Result<BTreeMap<String, PlatformProxyConfig>> {
        let Some(conn) = self.open_read()? else {
            return Ok(BTreeMap::new());
        };
        let mut stmt = conn
            .prepare("SELECT platform, parse_proxy, download_proxy FROM platform_proxies")
            .map_err(|_| self.db_read_error())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    PlatformProxyConfig {
                        parse_proxy: row.get(1)?,
                        download_proxy: row.get(2)?,
                    },
                ))
            })
            .map_err(|_| self.db_read_error())?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (platform, cfg) = row.map_err(|_| self.db_read_error())?;
            out.insert(platform, cfg);
        }
        Ok(out)
    }

    pub fn get_platform_proxy(&self, platform: PlatformId) -> Result<PlatformProxyConfig> {
        let Some(conn) = self.open_read()? else {
            return Ok(PlatformProxyConfig::default());
        };
        let row = conn
            .query_row(
                "SELECT parse_proxy, download_proxy FROM platform_proxies WHERE platform = ?1",
                params![platform.as_str()],
                |row| {
                    Ok(PlatformProxyConfig {
                        parse_proxy: row.get(0)?,
                        download_proxy: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|_| self.db_read_error())?;
        Ok(row.unwrap_or_default())
    }

    pub fn get_platform_state(
        &self,
        platform: PlatformId,
    ) -> Result<(PlatformProxyConfig, Option<String>)> {
        let Some(conn) = self.open_read()? else {
            return Ok((PlatformProxyConfig::default(), None));
        };
        let proxy = conn
            .query_row(
                "SELECT parse_proxy, download_proxy FROM platform_proxies WHERE platform = ?1",
                params![platform.as_str()],
                |row| {
                    Ok(PlatformProxyConfig {
                        parse_proxy: row.get(0)?,
                        download_proxy: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|_| self.db_read_error())?
            .unwrap_or_default();
        let cookie = conn
            .query_row(
                "SELECT cookie FROM platform_cookies WHERE platform = ?1",
                params![platform.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| self.db_read_error())?
            .filter(|value| !value.trim().is_empty());
        Ok((proxy, cookie))
    }

    pub fn set_proxy(&self, platform: PlatformId, proxy: &str, target: ProxyTarget) -> Result<Url> {
        let validated = validate_proxy_url(proxy)?;
        let normalized = validated.to_string();
        let mut conn = self.open_write()?;
        let tx = conn.transaction().map_err(|_| self.db_write_error())?;
        let mut entry = tx
            .query_row(
                "SELECT parse_proxy, download_proxy FROM platform_proxies WHERE platform = ?1",
                params![platform.as_str()],
                |row| {
                    Ok(PlatformProxyConfig {
                        parse_proxy: row.get(0)?,
                        download_proxy: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|_| self.db_read_error())?
            .unwrap_or_default();
        if matches!(target, ProxyTarget::Parse | ProxyTarget::All) {
            entry.parse_proxy = Some(normalized.clone());
        }
        if matches!(target, ProxyTarget::Download | ProxyTarget::All) {
            entry.download_proxy = Some(normalized);
        }
        tx.execute(
            "INSERT INTO platform_proxies (platform, parse_proxy, download_proxy, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(platform) DO UPDATE
             SET parse_proxy = excluded.parse_proxy,
                 download_proxy = excluded.download_proxy,
                 updated_at = excluded.updated_at",
            params![
                platform.as_str(),
                entry.parse_proxy,
                entry.download_proxy,
                unix_timestamp()
            ],
        )
        .map_err(|_| self.db_write_error())?;
        tx.commit().map_err(|_| self.db_write_error())?;
        Ok(validated)
    }

    pub fn clear_proxy(&self, platform: PlatformId, target: ProxyTarget) -> Result<bool> {
        if !self.ensure_safe_db_path(false)? {
            return Ok(false);
        }
        let mut conn = self.open_write()?;
        let tx = conn.transaction().map_err(|_| self.db_write_error())?;
        let Some(mut entry) = tx
            .query_row(
                "SELECT parse_proxy, download_proxy FROM platform_proxies WHERE platform = ?1",
                params![platform.as_str()],
                |row| {
                    Ok(PlatformProxyConfig {
                        parse_proxy: row.get(0)?,
                        download_proxy: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|_| self.db_read_error())?
        else {
            return Ok(false);
        };
        let mut changed = false;
        if matches!(target, ProxyTarget::Parse | ProxyTarget::All)
            && entry.parse_proxy.take().is_some()
        {
            changed = true;
        }
        if matches!(target, ProxyTarget::Download | ProxyTarget::All)
            && entry.download_proxy.take().is_some()
        {
            changed = true;
        }
        if !changed {
            return Ok(false);
        }
        if entry.parse_proxy.is_none() && entry.download_proxy.is_none() {
            tx.execute(
                "DELETE FROM platform_proxies WHERE platform = ?1",
                params![platform.as_str()],
            )
            .map_err(|_| self.db_write_error())?;
        } else {
            tx.execute(
                "UPDATE platform_proxies
                 SET parse_proxy = ?2, download_proxy = ?3, updated_at = ?4
                 WHERE platform = ?1",
                params![
                    platform.as_str(),
                    entry.parse_proxy,
                    entry.download_proxy,
                    unix_timestamp()
                ],
            )
            .map_err(|_| self.db_write_error())?;
        }
        tx.commit().map_err(|_| self.db_write_error())?;
        Ok(true)
    }

    fn open_read(&self) -> Result<Option<Connection>> {
        if !self.ensure_safe_db_path(false)? {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| self.db_open_error())?;
        conn.pragma_update(None, "busy_timeout", 5_000)
            .map_err(|_| self.db_open_error())?;
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| self.db_read_error())?;
        if version == 0 {
            return Ok(None);
        }
        Ok(Some(conn))
    }

    fn open_write(&self) -> Result<Connection> {
        self.ensure_safe_db_path(true)?;
        let mut conn = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| self.db_open_error())?;
        conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             PRAGMA journal_mode = DELETE;
             PRAGMA secure_delete = ON;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(|_| self.db_open_error())?;
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| self.db_read_error())?;
        if version < SCHEMA_VERSION {
            let tx = conn.transaction().map_err(|_| self.db_write_error())?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS settings (
                     key   TEXT PRIMARY KEY NOT NULL,
                     value TEXT NOT NULL
                 ) STRICT;

                 CREATE TABLE IF NOT EXISTS platform_cookies (
                     platform   TEXT PRIMARY KEY NOT NULL,
                     cookie     TEXT NOT NULL,
                     updated_at INTEGER NOT NULL
                 ) STRICT;

                 CREATE TABLE IF NOT EXISTS platform_proxies (
                     platform       TEXT PRIMARY KEY NOT NULL,
                     parse_proxy    TEXT,
                     download_proxy TEXT,
                     updated_at     INTEGER NOT NULL
                 ) STRICT;

                 PRAGMA user_version = 1;",
            )
            .map_err(|_| self.db_write_error())?;
            tx.commit().map_err(|_| self.db_write_error())?;
        }
        Ok(conn)
    }

    /// Rejects symlinks, non-regular files, and multi-hardlink DB paths; when
    /// `create_if_missing` is true, creates a new `0600` database file safely.
    fn ensure_safe_db_path(&self, create_if_missing: bool) -> Result<bool> {
        if self.path.file_name().is_none() {
            return Err(Error::Config(mogu::tf(
                "cli.db.invalid_path",
                &[("path", &self.path.display().to_string())],
            )));
        }
        self.reject_unsafe_sidecars()?;

        match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                self.validate_existing_file(&metadata)?;
                if create_if_missing {
                    enforce_private_permissions(&self.path).map_err(|source| Error::Storage {
                        path: self.path.clone(),
                        source,
                    })?;
                }
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !create_if_missing {
                    return Ok(false);
                }
                if let Some(parent) = self.path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|source| Error::Storage {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
                }
                match options.open(&self.path) {
                    Ok(_) => Ok(true),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        let metadata = std::fs::symlink_metadata(&self.path).map_err(|source| {
                            Error::Storage {
                                path: self.path.clone(),
                                source,
                            }
                        })?;
                        self.validate_existing_file(&metadata)?;
                        enforce_private_permissions(&self.path).map_err(|source| {
                            Error::Storage {
                                path: self.path.clone(),
                                source,
                            }
                        })?;
                        Ok(true)
                    }
                    Err(source) => Err(Error::Storage {
                        path: self.path.clone(),
                        source,
                    }),
                }
            }
            Err(source) => Err(Error::Storage {
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn validate_existing_file(&self, metadata: &std::fs::Metadata) -> Result<()> {
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(Error::Config(mogu::tf(
                "cli.db.not_regular_file",
                &[("path", &self.path.display().to_string())],
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(Error::Config(mogu::tf(
                    "cli.db.not_regular_file",
                    &[("path", &self.path.display().to_string())],
                )));
            }
        }
        Ok(())
    }

    fn reject_unsafe_sidecars(&self) -> Result<()> {
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut sidecar = self.path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let sidecar_path = PathBuf::from(sidecar);
            if let Ok(metadata) = std::fs::symlink_metadata(&sidecar_path)
                && (metadata.file_type().is_symlink() || !metadata.is_file())
            {
                return Err(Error::Config(mogu::tf(
                    "cli.db.not_regular_file",
                    &[("path", &sidecar_path.display().to_string())],
                )));
            }
        }
        Ok(())
    }

    fn db_open_error(&self) -> Error {
        Error::Config(mogu::tf(
            "cli.db.open_failed",
            &[("path", &self.path.display().to_string())],
        ))
    }

    fn db_read_error(&self) -> Error {
        Error::Config(mogu::tf(
            "cli.db.read_failed",
            &[("path", &self.path.display().to_string())],
        ))
    }

    fn db_write_error(&self) -> Error {
        Error::Config(mogu::tf(
            "cli.db.write_failed",
            &[("path", &self.path.display().to_string())],
        ))
    }
}

#[cfg(unix)]
fn enforce_private_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::symlink_metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn enforce_private_permissions(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

pub fn available_locales_csv() -> String {
    Locale::ALL
        .iter()
        .map(|locale| locale.code())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn parse_locale(raw: &str) -> Result<Locale> {
    Locale::parse(raw).ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.config.lang_invalid",
            &[("lang", raw), ("available", &available_locales_csv())],
        ))
    })
}

/// Resolves the active display locale with priority:
/// `--lang` > `MOGU_LANG` > saved SQLite `settings.lang` > `en`.
pub fn resolve_initial_locale(cli_lang: Option<&str>) -> Result<Locale> {
    if let Some(raw) = cli_lang {
        return parse_locale(raw);
    }
    if let Ok(raw) = env::var(LANG_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return parse_locale(trimmed);
        }
    }
    if let Ok(Some(saved)) = StateStore::default_store().get_lang() {
        return Ok(saved);
    }
    Ok(Locale::default())
}

fn global_fallback_proxy() -> Result<Option<Url>> {
    match env::var(PROXY_ENV) {
        Ok(raw) if !raw.trim().is_empty() => Ok(Some(validate_proxy_url(&raw)?)),
        _ => Ok(None),
    }
}

/// Resolves the parse-stage proxy for `platform`:
/// SQLite per-platform `parse_proxy` > `MOGU_PROXY` > direct.
pub fn resolve_parse_proxy(platform: PlatformId) -> Result<Option<Url>> {
    let stored = StateStore::default_store().get_platform_proxy(platform)?;
    if let Some(raw) = stored.parse_proxy.as_deref() {
        return Ok(Some(validate_proxy_url(raw)?));
    }
    global_fallback_proxy()
}

pub fn ffprobe_binary() -> PathBuf {
    env::var_os(FFPROBE_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("ffprobe"))
}

pub fn ytdlp_binary() -> PathBuf {
    env::var_os(YTDLP_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("yt-dlp"))
}

/// Matches a share URL against every compiled platform spec without constructing
/// HTTP clients or requiring platform credentials.
pub fn match_platform_static(input: &str) -> Result<(PlatformId, Url)> {
    for spec in mogu::PLATFORM_SPECS {
        match spec.extract_share_url(input) {
            Ok(url) => return Ok((spec.id(), url)),
            Err(Error::UnsupportedUrl) => {}
            Err(error) => return Err(error),
        }
    }
    Err(Error::UnsupportedUrl)
}

/// Builds a `Mogu` hub containing only the matched `platform`, reading its
/// proxy and cookie from the SQLite database once.
pub fn build_kit_for_platform(
    platform: PlatformId,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<Mogu> {
    let (proxy_cfg, stored_cookie) = StateStore::default_store().get_platform_state(platform)?;
    let options = build_resolver_options(
        Some(&proxy_cfg),
        stored_cookie,
        parse_proxy_override,
        cookie_override,
    )?;
    if platform == PlatformId::WeixinChannels && options.cookie.is_none() {
        return Err(Error::LoginRequired);
    }
    let resolved_platform = mogu::Platform::from_id(platform, options)?;
    MoguBuilder::new().platform(resolved_platform).build()
}

fn build_resolver_options(
    stored_proxy: Option<&PlatformProxyConfig>,
    stored_cookie: Option<String>,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<mogu::ResolverOptions> {
    let proxy = if let Some(raw) = parse_proxy_override {
        Some(validate_proxy_url(raw)?)
    } else if let Some(raw) = stored_proxy.and_then(|cfg| cfg.parse_proxy.as_deref()) {
        Some(validate_proxy_url(raw)?)
    } else {
        global_fallback_proxy()?
    };
    let cookie = if let Some(raw) = cookie_override {
        Some(mogu::CookieCredential::parse_flexible(raw)?)
    } else {
        stored_cookie.and_then(mogu::CookieCredential::new)
    };
    Ok(mogu::ResolverOptions::default()
        .with_proxy(proxy)
        .with_cookie(cookie))
}

pub fn load_platform_cookie(platform: PlatformId) -> Result<Option<String>> {
    if platform_auth_spec(platform).is_none() {
        return Ok(None);
    }
    StateStore::default_store().get_cookie(platform)
}

pub fn save_platform_cookie(platform: PlatformId, cookie: &str) -> Result<()> {
    if platform_auth_spec(platform).is_none() {
        return Err(Error::Config(mogu::tf(
            "cli.config.cookie_not_needed",
            &[("platform", platform.as_str())],
        )));
    }
    StateStore::default_store().set_cookie(platform, cookie)
}

pub fn clear_platform_cookie(platform: PlatformId) -> Result<bool> {
    if platform_auth_spec(platform).is_none() {
        return Err(Error::Config(mogu::tf(
            "cli.config.cookie_not_needed",
            &[("platform", platform.as_str())],
        )));
    }
    StateStore::default_store().clear_cookie(platform)
}

pub fn resolve_download_proxy(
    platform: PlatformId,
    cli_override: Option<&str>,
) -> Result<Option<Url>> {
    if let Some(raw) = cli_override {
        return Ok(Some(validate_proxy_url(raw)?));
    }
    let stored = StateStore::default_store().get_platform_proxy(platform)?;
    if let Some(raw) = stored.download_proxy.as_deref() {
        return Ok(Some(validate_proxy_url(raw)?));
    }
    global_fallback_proxy()
}

/// Returns `MOGU_OUT`, or `./downloads` when unset or empty.
pub fn default_output_dir() -> PathBuf {
    env::var_os(OUT_ENV)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./downloads"))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::load_dotenv_file;
    use super::{ProxyTarget, StateStore, parse_allowed_dotenv_entries};
    use mogu::{Locale, PlatformId};

    #[test]
    fn read_operations_do_not_create_database_file() {
        let dir = std::env::temp_dir().join(format!("mogu-db-readonly-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("mogu.db");
        let store = StateStore::at(&db_file);

        assert_eq!(store.get_lang().unwrap(), None);
        assert_eq!(store.get_cookie(PlatformId::Bilibili).unwrap(), None);
        assert!(store.load_all_proxies().unwrap().is_empty());
        assert!(store.load_cookie_platforms().unwrap().is_empty());
        assert!(!store.clear_cookie(PlatformId::Bilibili).unwrap());
        assert!(!store.clear_lang().unwrap());
        assert!(
            !store
                .clear_proxy(PlatformId::Bilibili, ProxyTarget::All)
                .unwrap()
        );
        assert!(!db_file.exists(), "read/clear must not create empty db");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cookies_round_trip_and_create_private_db() {
        let dir = std::env::temp_dir().join(format!("mogu-db-cookie-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("mogu.db");
        let store = StateStore::at(&db_file);

        store
            .set_cookie(PlatformId::Bilibili, "SESSDATA=abc; bili_jct=xyz")
            .unwrap();
        assert_eq!(
            store.get_cookie(PlatformId::Bilibili).unwrap().as_deref(),
            Some("SESSDATA=abc; bili_jct=xyz")
        );
        assert!(store.load_cookie_platforms().unwrap().contains("bilibili"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&db_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "SQLite credential DB must be 0600");
        }

        store
            .set_cookie(PlatformId::Bilibili, "SESSDATA=updated")
            .unwrap();
        assert_eq!(
            store.get_cookie(PlatformId::Bilibili).unwrap().as_deref(),
            Some("SESSDATA=updated")
        );

        assert!(store.clear_cookie(PlatformId::Bilibili).unwrap());
        assert!(!store.clear_cookie(PlatformId::Bilibili).unwrap());
        assert_eq!(store.get_cookie(PlatformId::Bilibili).unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proxy_store_persists_separately_for_parse_and_download() {
        let dir = std::env::temp_dir().join(format!("mogu-db-proxy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = StateStore::at(dir.join("mogu.db"));

        store
            .set_proxy(
                PlatformId::Douyin,
                "http://127.0.0.1:7890",
                ProxyTarget::Parse,
            )
            .unwrap();
        store
            .set_proxy(
                PlatformId::Douyin,
                "socks5h://127.0.0.1:7891",
                ProxyTarget::Download,
            )
            .unwrap();
        let cfg = store.get_platform_proxy(PlatformId::Douyin).unwrap();
        assert_eq!(cfg.parse_proxy.as_deref(), Some("http://127.0.0.1:7890/"));
        assert_eq!(
            cfg.download_proxy.as_deref(),
            Some("socks5h://127.0.0.1:7891")
        );

        assert!(
            store
                .clear_proxy(PlatformId::Douyin, ProxyTarget::Parse)
                .unwrap()
        );
        let cfg = store.get_platform_proxy(PlatformId::Douyin).unwrap();
        assert!(cfg.parse_proxy.is_none());
        assert_eq!(
            cfg.download_proxy.as_deref(),
            Some("socks5h://127.0.0.1:7891")
        );

        assert!(
            store
                .clear_proxy(PlatformId::Douyin, ProxyTarget::All)
                .unwrap()
        );
        assert!(store.load_all_proxies().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lang_setting_round_trips_and_preserves_proxies() {
        let dir = std::env::temp_dir().join(format!("mogu-db-lang-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = StateStore::at(dir.join("mogu.db"));

        assert_eq!(store.get_lang().unwrap(), None);
        store
            .set_proxy(
                PlatformId::Youtube,
                "http://127.0.0.1:7890",
                ProxyTarget::All,
            )
            .unwrap();
        store.set_lang(Locale::ZhTw).unwrap();
        assert_eq!(store.get_lang().unwrap(), Some(Locale::ZhTw));

        let proxy = store.get_platform_proxy(PlatformId::Youtube).unwrap();
        assert_eq!(proxy.parse_proxy.as_deref(), Some("http://127.0.0.1:7890/"));

        assert!(store.clear_lang().unwrap());
        assert!(!store.clear_lang().unwrap());
        assert_eq!(store.get_lang().unwrap(), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn state_store_rejects_symlinks() {
        let dir = std::env::temp_dir().join(format!("mogu-db-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.db");
        std::fs::write(&target, b"").unwrap();
        let link = dir.join("mogu.db");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let store = StateStore::at(&link);
        assert!(store.get_lang().is_err());
        assert!(store.set_lang(Locale::En).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dotenv_loader_only_imports_allowlisted_mogu_keys() {
        let dir = std::env::temp_dir().join(format!("mogu-env-allowlist-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".env");
        std::fs::write(
            &path,
            "LD_PRELOAD=/tmp/evil.so\n\
             PYTHONPATH=/tmp/evil\n\
             BILIBILI_COOKIE=SESSDATA=ignored\n\
             OUTPUT_DIR=./old\n\
             FFPROBE_PATH=/old/ffprobe\n\
             MOGU_DB=./custom.db\n\
             MOGU_LANG=zh-CN\n\
             MOGU_OUT=./media\n\
             MOGU_PROXY=http://127.0.0.1:7890\n\
             MOGU_FFPROBE=/usr/bin/ffprobe\n\
             MOGU_YTDLP=/usr/bin/yt-dlp\n\
             RUST_LOG=info\n",
        )
        .unwrap();

        let entries = parse_allowed_dotenv_entries(&path).unwrap();
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "MOGU_DB",
                "MOGU_LANG",
                "MOGU_OUT",
                "MOGU_PROXY",
                "MOGU_FFPROBE",
                "MOGU_YTDLP",
                "RUST_LOG",
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn dotenv_loader_rejects_symlinks() {
        let dir = std::env::temp_dir().join(format!("mogu-env-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.env");
        std::fs::write(&target, "MOGU_OUT=./out\n").unwrap();
        let link = dir.join(".env");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(load_dotenv_file(&link).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
