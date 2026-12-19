//! Load environment configuration, persistent platform proxy config, and construct `Mogu`.

use std::{
    collections::BTreeMap,
    env, fmt,
    fs::OpenOptions,
    io::{self, Read},
    path::{Path, PathBuf},
};

use mogu::{
    Error, Locale, Mogu, MoguBuilder, PLATFORM_AUTH_SPECS, PlatformId, Result, platform_auth_spec,
    validate_proxy_url,
};
use serde::{Deserialize, Serialize};
use url::Url;

const BILIBILI_COOKIE_ENV: &str = "BILIBILI_COOKIE";
const YUANBAO_COOKIE_ENV: &str = "YUANBAO_COOKIE";
const ENV_LOCAL_FILE: &str = ".env.local";
const ENV_FILE: &str = ".env";
const CONFIG_PATH_ENV: &str = "MOGU_CONFIG_PATH";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyTarget {
    Parse,
    Download,
    All,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformProxyConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parse_proxy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

#[derive(Default, Serialize, Deserialize)]
struct FileConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lang: Option<String>,
    #[serde(default)]
    platform: BTreeMap<String, PlatformProxyConfig>,
}

impl fmt::Debug for FileConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileConfig")
            .field("lang", &self.lang)
            .field("platforms", &self.platform.len())
            .finish()
    }
}

pub struct ProxyStore {
    path: PathBuf,
}

impl ProxyStore {
    pub fn default_store() -> Self {
        Self {
            path: default_config_path(),
        }
    }

    #[cfg(test)]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn load_all(&self) -> Result<BTreeMap<String, PlatformProxyConfig>> {
        Ok(self.read()?.platform)
    }

    pub fn get_lang(&self) -> Result<Option<Locale>> {
        let data = self.read()?;
        data.lang.as_deref().map(parse_locale).transpose()
    }

    pub fn set_lang(&self, locale: Locale) -> Result<()> {
        let mut data = self.read()?;
        data.lang = Some(locale.code().to_owned());
        self.write(&data)
    }

    pub fn clear_lang(&self) -> Result<bool> {
        let mut data = self.read()?;
        let changed = data.lang.take().is_some();
        if changed {
            self.write(&data)?;
        }
        Ok(changed)
    }

    pub fn get_platform(&self, platform: PlatformId) -> Result<PlatformProxyConfig> {
        let data = self.read()?;
        Ok(data
            .platform
            .get(platform.as_str())
            .cloned()
            .unwrap_or_default())
    }

    pub fn set_proxy(&self, platform: PlatformId, proxy: &str, target: ProxyTarget) -> Result<Url> {
        let validated = validate_proxy_url(proxy)?;
        let normalized = validated.to_string();
        let mut data = self.read()?;
        let entry = data
            .platform
            .entry(platform.as_str().to_owned())
            .or_default();
        if matches!(target, ProxyTarget::Parse | ProxyTarget::All) {
            entry.parse_proxy = Some(normalized.clone());
        }
        if matches!(target, ProxyTarget::Download | ProxyTarget::All) {
            entry.download_proxy = Some(normalized);
        }
        self.write(&data)?;
        Ok(validated)
    }

    pub fn clear_proxy(&self, platform: PlatformId, target: ProxyTarget) -> Result<bool> {
        let mut data = self.read()?;
        let key = platform.as_str();
        let Some(entry) = data.platform.get_mut(key) else {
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
        if entry.parse_proxy.is_none() && entry.download_proxy.is_none() {
            data.platform.remove(key);
        }
        if changed {
            self.write(&data)?;
        }
        Ok(changed)
    }

    fn read(&self) -> Result<FileConfig> {
        let Some(contents) =
            read_regular_text_if_present(&self.path).map_err(|source| Error::Storage {
                path: self.path.clone(),
                source,
            })?
        else {
            return Ok(FileConfig::default());
        };
        toml::from_str(&contents).map_err(|_| {
            Error::Config(mogu::tf(
                "cli.config.parse_failed",
                &[("path", &self.path.display().to_string())],
            ))
        })
    }

    fn write(&self, data: &FileConfig) -> Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| Error::Storage {
                path: parent.to_owned(),
                source,
            })?;
        }
        ensure_target_not_symlink(&self.path).map_err(|source| Error::Storage {
            path: self.path.clone(),
            source,
        })?;
        let encoded = toml::to_string_pretty(data)
            .map_err(|_| Error::Config(mogu::t("cli.config.serialize_failed").into()))?;
        mogu::write_private_file(&self.path, encoded.as_bytes()).map_err(|source| Error::Storage {
            path: self.path.clone(),
            source,
        })
    }
}

pub fn default_config_path() -> PathBuf {
    if let Some(explicit) = env::var_os(CONFIG_PATH_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("mogu").join("config.toml");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("mogu")
            .join("config.toml");
    }
    #[cfg(windows)]
    if let Some(appdata) = env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(appdata).join("mogu").join("config.toml");
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("mogu")
        .join("config.toml")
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
/// `--lang` > saved `config.toml` > `MOGU_LANG`/`LC_ALL`/`LC_MESSAGES`/`LANG` > `en`.
pub fn resolve_initial_locale(cli_lang: Option<&str>) -> Result<Locale> {
    if let Some(raw) = cli_lang {
        return parse_locale(raw);
    }
    if let Ok(Some(saved)) = ProxyStore::default_store().get_lang() {
        return Ok(saved);
    }
    Ok(Locale::detect_from_env())
}

/// Returns the CLI-managed credential file.
pub fn env_local_path() -> &'static Path {
    Path::new(ENV_LOCAL_FILE)
}

/// Loads allowlisted Mogu variables from `.env.local`, then `.env`, without
/// overriding process variables.
///
/// Only Mogu's own cookie and CLI keys are imported so an untrusted working
/// directory's `.env` cannot inject loader/interpreter variables (such as
/// `PYTHONPATH`, `LD_PRELOAD`, or `DYLD_INSERT_LIBRARIES`) or hijack
/// `MOGU_CONFIG_PATH` / `FFPROBE_PATH`.
pub fn load_dotenv() -> Result<()> {
    load_dotenv_file(env_local_path())?;
    load_dotenv_file(Path::new(ENV_FILE))
}

fn is_allowed_dotenv_key(key: &str) -> bool {
    matches!(key, "MOGU_LANG" | "OUTPUT_DIR" | "RUST_LOG")
        || PLATFORM_AUTH_SPECS.iter().any(|spec| spec.env_var == key)
}

fn open_regular_file_if_present(path: &Path) -> io::Result<Option<std::fs::File>> {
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
                mogu::t("auth.dotenv.not_regular_file"),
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
                mogu::t("auth.dotenv.not_regular_file"),
            ));
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            mogu::t("auth.dotenv.not_regular_file"),
        ));
    }
    Ok(Some(file))
}

fn read_regular_text_if_present(path: &Path) -> io::Result<Option<String>> {
    let Some(mut file) = open_regular_file_if_present(path)? else {
        return Ok(None);
    };
    let mut contents = String::new();
    file.read_to_string(&mut contents)?;
    Ok(Some(contents))
}

fn ensure_target_not_symlink(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            mogu::t("auth.dotenv.not_regular_file"),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn parse_allowed_dotenv_entries(path: &Path) -> Result<Vec<(String, String)>> {
    let Some(file) = open_regular_file_if_present(path).map_err(|error| {
        Error::Config(mogu::tf(
            "cli.config.dotenv_load_failed",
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
        match item {
            Ok((key, value)) => {
                if is_allowed_dotenv_key(&key) {
                    entries.push((key, value));
                }
            }
            Err(error) => {
                let detail = dotenv_error_detail(error, path);
                return Err(Error::Config(mogu::tf(
                    "cli.config.dotenv_load_failed",
                    &[("path", &path.display().to_string()), ("detail", &detail)],
                )));
            }
        }
    }
    Ok(entries)
}

fn load_dotenv_file(path: &Path) -> Result<()> {
    let entries = parse_allowed_dotenv_entries(path)?;
    for (key, value) in entries {
        if env::var_os(&key).is_none() {
            // SAFETY: `load_dotenv` runs during single-threaded CLI startup
            // before the Tokio runtime or any worker threads are spawned.
            unsafe {
                env::set_var(&key, &value);
            }
        }
    }
    Ok(())
}

/// Locates the offending physical line without ever echoing its content.
fn dotenv_line_number(path: &Path, offending: &str) -> Option<usize> {
    let contents = read_regular_text_if_present(path).ok()??;
    let offending = offending.trim();
    contents
        .lines()
        .position(|line| line.trim() == offending)
        .map(|index| index + 1)
}

fn dotenv_error_detail(error: dotenvy::Error, path: &Path) -> String {
    match error {
        // Avoid exposing the source line, which may contain credentials: the
        // parser's offset counts characters inside that hidden line, so report
        // the physical line number instead when it can be located.
        dotenvy::Error::LineParse(line, offset) => match dotenv_line_number(path, &line) {
            Some(number) => {
                let line_num = number.to_string();
                mogu::tf("cli.config.dotenv_line_error", &[("line", &line_num)])
            }
            None => {
                let offset_str = offset.to_string();
                mogu::tf("cli.config.dotenv_offset_error", &[("offset", &offset_str)])
            }
        },
        dotenvy::Error::Io(error) => error.to_string(),
        // Never format `VarError::NotUnicode(OsString)`, which embeds raw bytes.
        dotenvy::Error::EnvVar(_) => mogu::t("cli.config.dotenv_unknown_error").into(),
        _ => mogu::t("cli.config.dotenv_unknown_error").into(),
    }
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

pub fn build_kit() -> Result<Mogu> {
    build_kit_with_overrides(None, None, None)
}

/// Builds a `Mogu` hub containing only the matched `platform`, reading
/// `config.toml` once and initializing a single resolver client.
pub fn build_kit_for_platform(
    platform: PlatformId,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<Mogu> {
    let proxy_cfg = ProxyStore::default_store().get_platform(platform)?;
    let options = build_resolver_options(
        platform,
        Some(&proxy_cfg),
        parse_proxy_override,
        cookie_override,
    )?;
    if platform == PlatformId::WeixinChannels && options.cookie.is_none() {
        return Err(Error::LoginRequired);
    }
    let resolved_platform = build_single_platform(platform, options)?;
    MoguBuilder::new().platform(resolved_platform).build()
}

pub fn build_kit_with_overrides(
    target_platform: Option<PlatformId>,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<Mogu> {
    let stored_proxies = ProxyStore::default_store().load_all()?;
    let mut builder = MoguBuilder::new();
    for platform in PlatformId::ALL {
        let proxy_override = if target_platform == Some(platform) {
            parse_proxy_override
        } else {
            None
        };
        let ck_override = if target_platform == Some(platform) {
            cookie_override
        } else {
            None
        };
        let options = build_resolver_options(
            platform,
            stored_proxies.get(platform.as_str()),
            proxy_override,
            ck_override,
        )?;
        if platform == PlatformId::WeixinChannels && options.cookie.is_none() {
            continue;
        }
        builder = builder.platform(build_single_platform(platform, options)?);
    }
    builder.build()
}

fn cookie_env_key_for(platform: PlatformId) -> Option<&'static str> {
    match platform {
        PlatformId::Bilibili => Some(BILIBILI_COOKIE_ENV),
        PlatformId::WeixinChannels => Some(YUANBAO_COOKIE_ENV),
        _ => platform_auth_spec(platform).map(|spec| spec.env_var),
    }
}

fn build_resolver_options(
    platform: PlatformId,
    stored: Option<&PlatformProxyConfig>,
    parse_proxy_override: Option<&str>,
    cookie_override: Option<&str>,
) -> Result<mogu::ResolverOptions> {
    let proxy = if let Some(raw) = parse_proxy_override {
        Some(validate_proxy_url(raw)?)
    } else {
        stored
            .and_then(|cfg| cfg.parse_proxy.as_deref())
            .map(validate_proxy_url)
            .transpose()?
    };
    let cookie = if let Some(raw) = cookie_override {
        Some(mogu::CookieCredential::parse_flexible(raw)?)
    } else if let Some(key) = cookie_env_key_for(platform) {
        cookie_from_env(key)?.and_then(mogu::CookieCredential::new)
    } else {
        None
    };
    Ok(mogu::ResolverOptions::default()
        .with_proxy(proxy)
        .with_cookie(cookie))
}

fn build_single_platform(
    platform: PlatformId,
    options: mogu::ResolverOptions,
) -> Result<mogu::Platform> {
    Ok(match platform {
        PlatformId::Bangumi => {
            mogu::Platform::Bangumi(mogu::BangumiResolver::with_options(options)?)
        }
        PlatformId::Bilibili => {
            mogu::Platform::Bilibili(mogu::BilibiliResolver::with_options(options)?)
        }
        PlatformId::Coolapk => {
            mogu::Platform::Coolapk(mogu::CoolapkResolver::with_options(options)?)
        }
        PlatformId::Douban => mogu::Platform::Douban(mogu::DoubanResolver::with_options(options)?),
        PlatformId::Douyin => mogu::Platform::Douyin(mogu::DouyinResolver::with_options(options)?),
        PlatformId::Facebook => {
            mogu::Platform::Facebook(mogu::FacebookResolver::with_options(options)?)
        }
        PlatformId::Instagram => {
            mogu::Platform::Instagram(mogu::InstagramResolver::with_options(options)?)
        }
        PlatformId::Jandan => mogu::Platform::Jandan(mogu::JandanResolver::with_options(options)?),
        PlatformId::Kuaishou => {
            mogu::Platform::Kuaishou(mogu::KuaishouResolver::with_options(options)?)
        }
        PlatformId::Medium => mogu::Platform::Medium(mogu::MediumResolver::with_options(options)?),
        PlatformId::Pipix => mogu::Platform::Pipix(mogu::PipixResolver::with_options(options)?),
        PlatformId::Snapchat => {
            mogu::Platform::Snapchat(mogu::SnapchatResolver::with_options(options)?)
        }
        PlatformId::Threads => {
            mogu::Platform::Threads(mogu::ThreadsResolver::with_options(options)?)
        }
        PlatformId::Tieba => mogu::Platform::Tieba(mogu::TiebaResolver::with_options(options)?),
        PlatformId::Tiktok => mogu::Platform::Tiktok(mogu::TikTokResolver::with_options(options)?),
        PlatformId::Toutiao => {
            mogu::Platform::Toutiao(mogu::ToutiaoResolver::with_options(options)?)
        }
        PlatformId::Twitter => {
            mogu::Platform::Twitter(mogu::TwitterResolver::with_options(options)?)
        }
        PlatformId::Weibo => mogu::Platform::Weibo(mogu::WeiboResolver::with_options(options)?),
        PlatformId::WeixinArticle => {
            mogu::Platform::WeixinArticle(mogu::WeixinArticleResolver::with_options(options)?)
        }
        PlatformId::WeixinChannels => {
            mogu::Platform::WeixinChannels(mogu::WeixinChannelsResolver::with_options(options)?)
        }
        PlatformId::Xhs => mogu::Platform::Xhs(mogu::XhsResolver::with_options(options)?),
        PlatformId::Xiaoheihe => {
            mogu::Platform::Xiaoheihe(mogu::XiaoheiheResolver::with_options(options)?)
        }
        PlatformId::Youtube => {
            mogu::Platform::Youtube(mogu::YouTubeResolver::with_options(options)?)
        }
        PlatformId::Zhihu => mogu::Platform::Zhihu(mogu::ZhihuResolver::with_options(options)?),
        PlatformId::Zuiyou => mogu::Platform::Zuiyou(mogu::ZuiyouResolver::with_options(options)?),
    })
}

pub fn load_platform_cookie(platform: PlatformId) -> Result<Option<String>> {
    let Some(spec) = platform_auth_spec(platform) else {
        return Ok(None);
    };
    cookie_from_env(spec.env_var)
}

pub fn save_platform_cookie(platform: PlatformId, cookie: &str) -> Result<&'static str> {
    let spec = platform_auth_spec(platform).ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.config.cookie_not_needed",
            &[("platform", platform.as_str())],
        ))
    })?;
    save_cookie_env(spec.env_var, cookie)?;
    Ok(spec.env_var)
}

pub fn clear_platform_cookie(platform: PlatformId) -> Result<(&'static str, bool)> {
    let spec = platform_auth_spec(platform).ok_or_else(|| {
        Error::Config(mogu::tf(
            "cli.config.cookie_not_needed",
            &[("platform", platform.as_str())],
        ))
    })?;
    let removed = clear_cookie_env(spec.env_var)?;
    Ok((spec.env_var, removed))
}

pub fn resolve_download_proxy(
    platform: PlatformId,
    cli_override: Option<&str>,
) -> Result<Option<Url>> {
    if let Some(raw) = cli_override {
        return Ok(Some(validate_proxy_url(raw)?));
    }
    let stored = ProxyStore::default_store().get_platform(platform)?;
    stored
        .download_proxy
        .as_deref()
        .map(validate_proxy_url)
        .transpose()
}

fn cookie_from_env(key: &str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(value) if value.trim().is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(Error::Config(mogu::tf(
            "cli.config.env_not_unicode",
            &[("key", key)],
        ))),
    }
}

/// Returns `OUTPUT_DIR`, or `./downloads` when unset or empty.
pub fn default_output_dir() -> PathBuf {
    env::var_os("OUTPUT_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("./downloads"))
}

fn save_cookie_env(key: &str, cookie: &str) -> Result<()> {
    let path = env_local_path();
    mogu::auth::upsert_dotenv_var(path, key, cookie).map_err(|error| {
        Error::Config(mogu::tf(
            "cli.config.env_write_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ))
    })?;
    Ok(())
}

fn clear_cookie_env(key: &str) -> Result<bool> {
    let path = env_local_path();
    mogu::auth::remove_dotenv_var(path, key).map_err(|error| {
        Error::Config(mogu::tf(
            "cli.config.env_update_failed",
            &[
                ("path", &path.display().to_string()),
                ("error", &error.to_string()),
            ],
        ))
    })
}

pub fn save_bilibili_cookie(cookie: &str) -> Result<()> {
    save_cookie_env(BILIBILI_COOKIE_ENV, cookie)
}

pub fn clear_bilibili_cookie() -> Result<bool> {
    clear_cookie_env(BILIBILI_COOKIE_ENV)
}

pub fn save_yuanbao_cookie(cookie: &str) -> Result<()> {
    save_cookie_env(YUANBAO_COOKIE_ENV, cookie)
}

pub fn clear_yuanbao_cookie() -> Result<bool> {
    clear_cookie_env(YUANBAO_COOKIE_ENV)
}

#[cfg(test)]
mod tests {
    use super::{
        ProxyStore, ProxyTarget, dotenv_error_detail, load_dotenv_file,
        parse_allowed_dotenv_entries,
    };
    use mogu::PlatformId;

    #[test]
    fn dotenv_parse_errors_do_not_expose_secret_lines() {
        let missing = std::path::Path::new("/nonexistent/.env.local");
        let detail = dotenv_error_detail(
            dotenvy::Error::LineParse("YUANBAO_COOKIE=secret".into(), 7),
            missing,
        );
        assert_eq!(detail, "syntax error (offset 7)");
        assert!(!detail.contains("secret"));
    }

    #[test]
    fn dotenv_parse_errors_report_the_physical_line_number() {
        let dir = std::env::temp_dir().join(format!("mogu-dotenv-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".env.local");
        // An unterminated quote on the fourth physical line.
        std::fs::write(
            &path,
            "OUTPUT_DIR=./out\nBILIBILI_COOKIE=a=1\nRUST_LOG=info\nYUANBAO_COOKIE=\"secret\n",
        )
        .unwrap();

        // The CLI loader reports the same detail.
        assert_eq!(
            load_dotenv_file(&path).unwrap_err().to_string(),
            format!(
                "Configuration error: Failed to load {}: syntax error (line 4)",
                path.display()
            )
        );

        let error = dotenvy::from_path(&path).unwrap_err();
        let detail = dotenv_error_detail(error, &path);
        assert_eq!(detail, "syntax error (line 4)");
        assert!(!detail.contains("secret"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn proxy_store_sets_reads_and_clears_per_target() {
        let dir = std::env::temp_dir().join(format!("mogu-proxy-{}", uuid::Uuid::new_v4()));
        let store = ProxyStore::at(dir.join("config.toml"));

        assert_eq!(
            store.get_platform(PlatformId::Bilibili).unwrap(),
            Default::default()
        );

        store
            .set_proxy(
                PlatformId::Bilibili,
                "http://127.0.0.1:7890",
                ProxyTarget::All,
            )
            .unwrap();
        let cfg = store.get_platform(PlatformId::Bilibili).unwrap();
        assert_eq!(cfg.parse_proxy.as_deref(), Some("http://127.0.0.1:7890/"));
        assert_eq!(
            cfg.download_proxy.as_deref(),
            Some("http://127.0.0.1:7890/")
        );

        assert!(
            store
                .clear_proxy(PlatformId::Bilibili, ProxyTarget::Download)
                .unwrap()
        );
        let cfg = store.get_platform(PlatformId::Bilibili).unwrap();
        assert!(cfg.parse_proxy.is_some());
        assert!(cfg.download_proxy.is_none());

        assert!(
            store
                .clear_proxy(PlatformId::Bilibili, ProxyTarget::All)
                .unwrap()
        );
        assert!(
            !store
                .clear_proxy(PlatformId::Bilibili, ProxyTarget::All)
                .unwrap()
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn proxy_store_persists_and_clears_display_language() {
        let dir = std::env::temp_dir().join(format!("mogu-lang-{}", uuid::Uuid::new_v4()));
        let store = ProxyStore::at(dir.join("config.toml"));

        assert_eq!(store.get_lang().unwrap(), None);
        store.set_lang(mogu::Locale::Ja).unwrap();
        assert_eq!(store.get_lang().unwrap(), Some(mogu::Locale::Ja));
        store.set_lang(mogu::Locale::Ru).unwrap();
        assert_eq!(store.get_lang().unwrap(), Some(mogu::Locale::Ru));
        assert!(store.clear_lang().unwrap());
        assert_eq!(store.get_lang().unwrap(), None);
        assert!(!store.clear_lang().unwrap());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn match_platform_static_detects_weixin_channels_without_credentials() {
        let (platform, url) =
            super::match_platform_static("看看 https://weixin.qq.com/sph/AzJ7CGPYWD").unwrap();
        assert_eq!(platform, PlatformId::WeixinChannels);
        assert_eq!(url.as_str(), "https://weixin.qq.com/sph/AzJ7CGPYWD");
    }

    #[test]
    fn dotenv_loader_filters_to_allowlisted_keys_only() {
        let dir = std::env::temp_dir().join(format!("mogu-dotenv-allow-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".env");
        std::fs::write(
            &path,
            "PYTHONPATH=/tmp/evil\n\
             LD_PRELOAD=/tmp/evil.so\n\
             DYLD_INSERT_LIBRARIES=/tmp/evil.dylib\n\
             MOGU_CONFIG_PATH=/tmp/evil.toml\n\
             FFPROBE_PATH=/tmp/evil-ffprobe\n\
             OUTPUT_DIR=./out\n\
             MOGU_LANG=en\n\
             BILIBILI_COOKIE=SESSDATA=ok\n",
        )
        .unwrap();

        let entries = parse_allowed_dotenv_entries(&path).unwrap();
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["OUTPUT_DIR", "MOGU_LANG", "BILIBILI_COOKIE"]);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dotenv_loader_and_proxy_store_reject_symlinks() {
        let dir = std::env::temp_dir().join(format!("mogu-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target");
        std::fs::write(&target, "OUTPUT_DIR=./out\n").unwrap();

        let env_link = dir.join(".env.local");
        std::os::unix::fs::symlink(&target, &env_link).unwrap();
        assert!(parse_allowed_dotenv_entries(&env_link).is_err());

        let cfg_link = dir.join("config.toml");
        std::os::unix::fs::symlink(&target, &cfg_link).unwrap();
        let store = ProxyStore::at(&cfg_link);
        assert!(store.load_all().is_err());
        assert!(store.set_lang(mogu::Locale::En).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dotenv_env_var_error_redacts_non_unicode_payload() {
        let detail = dotenv_error_detail(
            dotenvy::Error::EnvVar(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "super-secret-value",
            ))),
            std::path::Path::new("/nonexistent/.env.local"),
        );
        assert!(!detail.contains("super-secret-value"));
    }
}
