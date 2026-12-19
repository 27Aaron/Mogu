use std::{fmt, time::Duration};

use serde_json::{Value, json};
use url::Url;
use wreq::{Client, StatusCode};

use crate::{
    Error, ResolvedPost, Result,
    platforms::{
        PlatformResolver, PlatformSpec,
        tls_client::{browser_tls_client, read_wreq_body_limited},
        util::{DEFAULT_RESOLVE_TIMEOUT, ResolverOptions, resolve_with_timeout},
    },
};

use super::{SPEC, extract_share_url, parse::parse_graphql_post, share::extract_post_id};

const GRAPHQL_URL: &str = "https://medium.com/_/graphql";
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const GRAPHQL_QUERY: &str = r#"
query P($id: ID!) {
  post(id: $id) {
    title
    isLocked
    content {
      bodyModel {
        paragraphs {
          type
          text
          href
          markups { type start end href }
          metadata { id originalWidth originalHeight }
          codeBlockMetadata { lang }
          iframe { mediaResource { href iframeSrc title } }
          mixtapeMetadata { href }
        }
      }
    }
  }
}
"#;

#[derive(Clone)]
pub struct MediumResolver {
    client: Client,
    timeout: Duration,
    proxy: Option<Url>,
}

impl fmt::Debug for MediumResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MediumResolver")
            .field("timeout", &self.timeout)
            .field("has_proxy", &self.proxy.is_some())
            .finish_non_exhaustive()
    }
}

impl MediumResolver {
    pub fn new() -> Result<Self> {
        Self::with_options(ResolverOptions::default())
    }

    pub fn with_options(options: ResolverOptions) -> Result<Self> {
        let timeout = options.timeout.unwrap_or(DEFAULT_RESOLVE_TIMEOUT);
        let client = browser_tls_client(
            timeout,
            options.proxy.as_ref(),
            false,
            "無法初始化 Medium TLS 用戶端",
        )?;
        Ok(Self {
            client,
            timeout,
            proxy: options.proxy,
        })
    }

    pub async fn resolve_text(&self, input: &str) -> Result<ResolvedPost> {
        let url = extract_share_url(input)?;
        self.resolve_url(&url).await
    }

    pub async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        crate::platforms::util::ensure_direct_url_host(url, &["medium.com"])?;
        let url = extract_share_url(url.as_str())?;
        resolve_with_timeout(
            self.timeout,
            self.resolve_normalized(&url),
            "Medium 解析逾時",
        )
        .await
    }

    async fn resolve_normalized(&self, url: &Url) -> Result<ResolvedPost> {
        let post_id = extract_post_id(url).ok_or(Error::UnsupportedUrl)?;
        let body = json!([{
            "operationName": "P",
            "variables": { "id": post_id },
            "query": GRAPHQL_QUERY,
        }]);
        let response = self
            .client
            .post(GRAPHQL_URL)
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                if err.is_timeout() {
                    Error::Network("Medium 請求逾時".into())
                } else {
                    Error::Network("Medium 請求失敗".into())
                }
            })?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => return Err(Error::RateLimited),
            StatusCode::NOT_FOUND | StatusCode::GONE => return Err(Error::NotFound),
            status if !status.is_success() => {
                return Err(Error::Network(format!(
                    "Medium GraphQL 回傳 HTTP {}",
                    status.as_u16()
                )));
            }
            _ => {}
        }
        let bytes = read_wreq_body_limited(
            response,
            MAX_JSON_BYTES,
            "讀取 Medium 回應逾時",
            "讀取 Medium 回應失敗",
        )
        .await?;
        let payload: Value = serde_json::from_slice(&bytes).map_err(|_| Error::UpstreamChanged)?;
        parse_graphql_post(url, &post_id, &payload)
    }
}

impl PlatformResolver for MediumResolver {
    fn spec(&self) -> &'static PlatformSpec {
        &SPEC
    }

    async fn resolve_url(&self, url: &Url) -> Result<ResolvedPost> {
        Self::resolve_url(self, url).await
    }

    fn proxy(&self) -> Option<&Url> {
        self.proxy.as_ref()
    }
}
