pub mod api;
pub mod link;
pub mod parse;

use async_trait::async_trait;
use url::Url;

use crate::{
    error::{Error, Result},
    http::{DownloadIdentity, api_client},
    model::{PlatformId, Post},
    platforms::{ParseRequest, Platform},
};

use self::link::BilibiliRef;

#[derive(Debug, Default)]
pub struct BilibiliPlatform;

impl BilibiliPlatform {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Platform for BilibiliPlatform {
    fn id(&self) -> PlatformId {
        PlatformId::Bilibili
    }

    fn display_name(&self) -> &'static str {
        "哔哩哔哩"
    }

    fn supported_types(&self) -> &'static [&'static str] {
        &["视频", "动态", "音乐"]
    }

    fn extract_url(&self, input: &str) -> Result<Url> {
        link::extract(input)
    }

    async fn resolve(&self, url: Url, request: &ParseRequest) -> Result<Post> {
        let target = link::normalize(&url)?;
        let client = api_client(request.proxy.clone())?;
        let target = api::resolve_target(&client, target, request.cookie.clone()).await?;
        match target {
            BilibiliRef::Video { bvid, page, url } => {
                let view = api::fetch_video_view(&client, &bvid, request.cookie.clone()).await?;
                let metadata = parse::parse_view(&view, page)?;
                let buvid = api::fetch_buvid(&client).await?;
                let durl = api::fetch_playurl(
                    &client,
                    &bvid,
                    metadata.cid,
                    request.cookie.clone(),
                    &buvid,
                    1,
                )
                .await;
                let dash = api::fetch_playurl(
                    &client,
                    &bvid,
                    metadata.cid,
                    request.cookie.clone(),
                    &buvid,
                    4048,
                )
                .await;
                let (durl_payload, dash_payload) = match (durl, dash) {
                    (Ok(durl), Ok(dash)) => (Some(durl), Some(dash)),
                    (Ok(durl), Err(_)) => (Some(durl), None),
                    (Err(_), Ok(dash)) => (None, Some(dash)),
                    (Err(error), Err(_)) => return Err(error),
                };
                parse::build_video_post(
                    metadata,
                    durl_payload.as_deref(),
                    dash_payload.as_deref(),
                    url.as_str(),
                )
            }
            BilibiliRef::Opus { id, .. } => {
                let buvid = api::fetch_buvid(&client).await?;
                let payload = api::fetch_opus(&client, &id, request.cookie.clone(), &buvid).await?;
                parse::parse_opus(&payload, &id)
            }
            BilibiliRef::Audio { sid, .. } => {
                let info = api::fetch_audio_info(&client, &sid, request.cookie.clone()).await?;
                let play = api::fetch_audio_url(&client, &sid, request.cookie.clone()).await?;
                parse::parse_audio(&info, &play, &sid)
            }
            BilibiliRef::Short { .. } => Err(Error::UpstreamChanged),
        }
    }

    fn download_identity(&self) -> DownloadIdentity {
        DownloadIdentity {
            origin: Some("https://www.bilibili.com".into()),
            referer: Some("https://www.bilibili.com/".into()),
            user_agent: crate::http::BROWSER_USER_AGENT.to_owned(),
        }
    }

    fn is_media_host(&self, host: &str) -> bool {
        parse::is_reviewed_media_host(host)
    }
}
