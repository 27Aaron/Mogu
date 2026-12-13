//! Load environment configuration and construct `Mogu`.

use std::{
    env,
    path::{Path, PathBuf},
};

use mogu::{Error, Mogu, MoguBuilder, Result};

const BILIBILI_COOKIE_ENV: &str = "BILIBILI_COOKIE";
const YUANBAO_COOKIE_ENV: &str = "YUANBAO_COOKIE";
const ENV_LOCAL_FILE: &str = ".env.local";
const ENV_FILE: &str = ".env";

/// Returns the CLI-managed credential file.
pub fn env_local_path() -> &'static Path {
    Path::new(ENV_LOCAL_FILE)
}

/// Loads `.env.local`, then `.env`, without overriding process variables.
pub fn load_dotenv() -> Result<()> {
    load_dotenv_file(env_local_path())?;
    load_dotenv_file(Path::new(ENV_FILE))
}

fn load_dotenv_file(path: &Path) -> Result<()> {
    match dotenvy::from_path(path) {
        Ok(_) => Ok(()),
        Err(error) if error.not_found() => Ok(()),
        Err(error) => {
            let detail = dotenv_error_detail(error, path);
            Err(Error::Config(format!(
                "無法載入 {}: {detail}",
                path.display()
            )))
        }
    }
}

/// Locates the offending physical line without ever echoing its content.
fn dotenv_line_number(path: &Path, offending: &str) -> Option<usize> {
    let contents = std::fs::read_to_string(path).ok()?;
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
            Some(number) => format!("格式錯誤（第 {number} 行）"),
            None => format!("格式錯誤（位置 {offset}）"),
        },
        dotenvy::Error::Io(error) => error.to_string(),
        dotenvy::Error::EnvVar(error) => error.to_string(),
        _ => "未知錯誤".into(),
    }
}

/// Builds a resolver set from the credential environment variables.
pub fn build_kit() -> Result<Mogu> {
    let mut builder = MoguBuilder::new();
    if let Some(cookie) = cookie_from_env(BILIBILI_COOKIE_ENV)? {
        builder = builder.bilibili_with_cookie(cookie)?;
    } else {
        builder = builder.bilibili()?;
    }
    builder = builder.coolapk()?;
    builder = builder.douyin()?;
    builder = builder.jandan()?;
    builder = builder.pipix()?;
    builder = builder.tieba()?;
    builder = builder.toutiao()?;
    builder = builder.weibo()?;
    builder = builder.weixin_article()?;
    if let Some(cookie) = cookie_from_env(YUANBAO_COOKIE_ENV)? {
        builder = builder.weixin_channels(cookie)?;
    }
    builder = builder.zuiyou()?;
    builder.build()
}

fn cookie_from_env(key: &str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(value) if value.trim().is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => {
            Err(Error::Config(format!("{key} 必須是有效的 Unicode 字串")))
        }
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
    mogu::auth::upsert_dotenv_var(path, key, cookie)
        .map_err(|error| Error::Config(format!("無法寫入 {}: {error}", path.display())))?;
    Ok(())
}

fn clear_cookie_env(key: &str) -> Result<bool> {
    let path = env_local_path();
    mogu::auth::remove_dotenv_var(path, key)
        .map_err(|error| Error::Config(format!("無法更新 {}: {error}", path.display())))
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
    use super::{dotenv_error_detail, load_dotenv_file};

    #[test]
    fn dotenv_parse_errors_do_not_expose_secret_lines() {
        let missing = std::path::Path::new("/nonexistent/.env.local");
        let detail = dotenv_error_detail(
            dotenvy::Error::LineParse("YUANBAO_COOKIE=secret".into(), 7),
            missing,
        );
        assert_eq!(detail, "格式錯誤（位置 7）");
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
            format!("設定錯誤：無法載入 {}: 格式錯誤（第 4 行）", path.display())
        );

        let error = dotenvy::from_path(&path).unwrap_err();
        let detail = dotenv_error_detail(error, &path);
        assert_eq!(detail, "格式錯誤（第 4 行）");
        assert!(!detail.contains("secret"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
