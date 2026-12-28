//! A response whose body arrives in chunks.

use std::fmt;

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

use crate::error::{ErrorKind, NetError};

/// Chunks still on their way.
///
/// The transport is polled on the I/O runtime; a [`Body`] hands the chunks to
/// whoever reads them, on whatever thread that is. Dropping the last unread
/// body closes the connection, so a response nobody reads costs nothing.
pub struct Body {
    chunks: mpsc::Receiver<Result<Bytes, NetError>>,
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Body").finish_non_exhaustive()
    }
}

impl Body {
    /// Chunks held for the reader before the transport has to wait.
    const QUEUE: usize = 4;

    /// Read a transport stream into a new body.
    pub(crate) fn pump<S>(stream: S) -> Self
    where
        S: tokio_stream::Stream<Item = wreq::Result<Bytes>> + Send + 'static,
    {
        let (sender, chunks) = mpsc::channel(Self::QUEUE);
        tokio::spawn(async move {
            let mut stream = std::pin::pin!(stream);
            while let Some(chunk) = stream.next().await {
                let failed = chunk.is_err();
                let chunk = chunk.map_err(|error| NetError::from_wreq(&error));
                if sender.send(chunk).await.is_err() || failed {
                    return;
                }
            }
        });
        Self { chunks }
    }

    /// The next chunk, or `None` once the body is complete.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, NetError>> {
        self.chunks.recv().await
    }

    /// The rest of the body, refusing more than `limit` bytes.
    pub async fn read_to_end(mut self, limit: Option<usize>) -> Result<Vec<u8>, NetError> {
        let mut out = Vec::new();
        while let Some(chunk) = self.chunks.recv().await {
            let chunk = chunk?;
            if let Some(limit) = limit
                && out.len() + chunk.len() > limit
            {
                return Err(NetError::new(
                    ErrorKind::TooLarge,
                    format!("body is larger than {limit} bytes"),
                ));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }
}

/// A response head and its body.
pub struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    url: String,
    http_version: &'static str,
    body: Body,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("url", &self.url)
            .field("http_version", &self.http_version)
            .finish_non_exhaustive()
    }
}

impl Response {
    pub(crate) fn from_wreq(response: wreq::Response) -> Self {
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let url = response.uri().to_string();
        let http_version = match response.version() {
            wreq::Version::HTTP_3 => "3",
            wreq::Version::HTTP_2 => "2",
            wreq::Version::HTTP_10 => "1.0",
            wreq::Version::HTTP_09 => "0.9",
            _ => "1.1",
        };
        let body = Body::pump(response.bytes_stream());
        Self {
            status,
            headers,
            url,
            http_version,
            body,
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    /// `true` for 2xx.
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Every header, by lower-cased name, in the order they arrived.
    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The first value of `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The URL the response came from, after redirects.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `"1.1"`, `"2"` or `"3"`.
    pub fn http_version(&self) -> &'static str {
        self.http_version
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("content-type")
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length")
            .and_then(|value| value.parse().ok())
    }

    /// The type and subtype of the content type, such as `text/html`.
    pub fn mime(&self) -> Option<&str> {
        let content_type = self.content_type()?;
        Some(content_type.split(';').next()?.trim())
    }

    /// The charset parameter of the content type, when there is one.
    pub fn charset(&self) -> Option<&str> {
        let content_type = self.content_type()?;
        content_type
            .split(';')
            .skip(1)
            .map(|parameter| parameter.trim())
            .find_map(|parameter| {
                let (name, value) = parameter.split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("charset")
                    .then(|| value.trim().trim_matches('"'))
            })
    }

    pub fn body_mut(&mut self) -> &mut Body {
        &mut self.body
    }

    /// Read the whole body, refusing more than `limit` bytes.
    pub async fn bytes(self, limit: Option<usize>) -> Result<Vec<u8>, NetError> {
        self.body.read_to_end(limit).await
    }
}
