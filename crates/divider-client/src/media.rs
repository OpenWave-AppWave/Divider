//! File preview on the host (spec 022 contracts/client-api.md): video and
//! audio details through `media.probe`, and the static server behind
//! "Open in browser" (`serve.*`, research R17).

use std::sync::Arc;

use divider_proto::media::{
    MediaInfo, MediaParams, POSTER_MAX_BYTES, PosterFailed, PosterHeader, PosterPlan,
    STREAM_MEDIA_PROBE, ServeParams, ServeResult, ServeStopParams,
};
use divider_proto::rpc::{capability, code, method};
use serde::Deserialize;

use crate::files::{Reader, cut, rpc};
use crate::link::Link;
use crate::{Client, Error};

/// What `media.probe` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProbe {
    pub info: MediaInfo,
    /// PNG bytes.
    pub poster: Option<Vec<u8>>,
    pub poster_error: Option<String>,
}

/// The line after the header: a poster or why there is none.
#[derive(Deserialize)]
#[serde(untagged)]
enum PosterLine {
    Picture(PosterHeader),
    Failed(PosterFailed),
}

impl Client {
    /// `media`, `files` and `streams` were negotiated.
    pub fn has_media(&self) -> bool {
        let info = self.info();
        info.has(capability::MEDIA) && info.has(capability::FILES) && info.has(capability::STREAMS)
    }

    /// `serve`, `ports` and `streams` were negotiated.
    pub fn has_serve(&self) -> bool {
        let info = self.info();
        info.has(capability::SERVE) && info.has(capability::PORTS) && info.has(capability::STREAMS)
    }

    /// Details (and the poster when `poster`) of a media file on the host.
    /// `MEDIA_UNSUPPORTED` without sending when the host lacks `media`; a
    /// cut connection is retried once.
    pub async fn media_probe(&self, path: &str, poster: bool) -> Result<MediaProbe, Error> {
        if !self.has_media() {
            return Err(rpc(
                code::MEDIA_UNSUPPORTED,
                "the host runs an older Divider without media details",
            ));
        }
        let mut link = self.shared.link()?;
        let mut attempt = 0;
        loop {
            match self.probe_once(&link, path, poster).await {
                Err(e) if cut(&e) && attempt == 0 => {
                    attempt += 1;
                    link = self.shared.next_link(&link).await.map_err(|_| e)?;
                }
                r => return r,
            }
        }
    }

    async fn probe_once(
        &self,
        link: &Arc<Link>,
        path: &str,
        poster: bool,
    ) -> Result<MediaProbe, Error> {
        let params = MediaParams {
            path: path.into(),
            poster,
        };
        let s = crate::stream::open(
            &self.shared.streams,
            link.clone(),
            STREAM_MEDIA_PROBE,
            serde_json::to_value(params).expect("params serialize"),
        )?;
        let mut r = Reader::new(s);
        r.s.finish();
        let info: MediaInfo = r.line().await?;
        let mut out = MediaProbe {
            info,
            poster: None,
            poster_error: None,
        };
        if out.info.poster != PosterPlan::Follows {
            return Ok(out);
        }
        match r.line::<PosterLine>().await? {
            PosterLine::Failed(f) => out.poster_error = Some(f.poster_error),
            PosterLine::Picture(h) => {
                if h.size > POSTER_MAX_BYTES {
                    return Err(Error::Protocol("poster larger than 2 MiB".into()));
                }
                let mut bytes = Vec::with_capacity(h.size as usize);
                while (bytes.len() as u64) < h.size {
                    match r.chunk().await {
                        Some(c) => bytes.extend_from_slice(&c?),
                        None => return Err(Error::Protocol("the poster ended early".into())),
                    }
                }
                bytes.truncate(h.size as usize);
                out.poster = Some(bytes);
            }
        }
        Ok(out)
    }

    /// Starts (or finds) the static server of `path`'s folder.
    pub async fn serve_start(&self, path: &str) -> Result<ServeResult, Error> {
        self.serve_call(method::SERVE_START, ServeParams { path: path.into() })
            .await
    }

    /// Stops a static server (unknown ids are fine).
    pub async fn serve_stop(&self, id: u64) -> Result<(), Error> {
        let _: serde_json::Value = self
            .serve_call(method::SERVE_STOP, ServeStopParams { id })
            .await?;
        Ok(())
    }

    async fn serve_call<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize,
    ) -> Result<T, Error> {
        if !self.has_serve() {
            return Err(rpc(
                code::SERVE_UNSUPPORTED,
                "the host runs an older Divider without Open in browser",
            ));
        }
        self.shared.link()?.call(name, params).await
    }
}
