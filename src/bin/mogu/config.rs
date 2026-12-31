//! SQLite-backed persistent locale settings and dotenv loading for the CLI.

use std::{
    env,
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
};

use mogu::{Error, Locale, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

const ENV_FILE: &str = ".env";
const DEFAULT_DB_FILE: &str = "mogu.db";
const DB_ENV: &str = "MOGU_DB";
const LANG_ENV: &str = "MOGU_LANG";
const FFPROBE_ENV: &str = "MOGU_FFPROBE";
const YTDLP_ENV: &str = "MOGU_YTDLP";
const SCHEMA_VERSION: i64 = 1;
const LANG_SETTING_KEY: &str = "lang";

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
        DB_ENV | LANG_ENV | FFPROBE_ENV | YTDLP_ENV | "RUST_LOG"
    )
}

fn open_regular_env_file_if_present(path: &Path) -> io::Result<Option<std::fs::File>> {
    #[cfg(not(unix))]
    {
        let metadata = std::fs::symlink_metadata(path)?;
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

/// SQLite-backed persistent store for display locale.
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

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::load_dotenv_file;
    use super::{StateStore, parse_allowed_dotenv_entries};
    use mogu::Locale;

    #[test]
    fn read_operations_do_not_create_database_file() {
        let dir = std::env::temp_dir().join(format!("mogu-db-readonly-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("mogu.db");
        let store = StateStore::at(&db_file);

        assert_eq!(store.get_lang().unwrap(), None);
        assert!(!store.clear_lang().unwrap());
        assert!(!db_file.exists(), "read/clear must not create empty db");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lang_setting_round_trips() {
        let dir = std::env::temp_dir().join(format!("mogu-db-lang-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = StateStore::at(dir.join("mogu.db"));

        assert_eq!(store.get_lang().unwrap(), None);
        store.set_lang(Locale::ZhCn).unwrap();
        assert_eq!(store.get_lang().unwrap(), Some(Locale::ZhCn));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("mogu.db"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "SQLite state DB must be 0600");
        }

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
                "MOGU_FFPROBE",
                "MOGU_YTDLP",
                "RUST_LOG"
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
        std::fs::write(&target, "MOGU_LANG=en\n").unwrap();
        let link = dir.join(".env");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(load_dotenv_file(&link).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
