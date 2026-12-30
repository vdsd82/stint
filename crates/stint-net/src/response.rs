//! A response whose body arrives in chunks.

use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

use crate::error::{ErrorKind, NetError};
use crate::watch::{Ending, Watched};

/// The most of a watched body that is kept for its watch.
const MAX_WATCHED: usize = 64 << 20;

/// How much is read for the watch alone, and for how long.
const MAX_UNREAD: usize = 1 << 20;
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(1);

/// What became of a body that was read on someone's behalf.
#[derive(Clone, Debug)]
pub(crate) enum Kept {
    /// The whole body, as it was read.
    Whole(Bytes),
    /// More came than was to be kept; nothing is.
    TooLarge,
    /// The body failed, or was abandoned before it ended.
    Failed(NetError),
}

/// Whether a chunk of this length is still worth keeping for another,
/// asked of each as it comes.
pub(crate) type Keeping = Arc<dyn Fn(usize) -> bool + Send + Sync>;

/// What to do with what is read, for another.
pub(crate) struct Reads {
    /// The most that is kept; past it, nothing is.
    pub limit: usize,
    pub wanted: Keeping,
    pub done: Box<dyn FnOnce(Kept) + Send>,
}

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
        Self::read(stream, None)
    }

    /// A body that is already whole, which needs no runtime to read.
    pub(crate) fn whole(bytes: Bytes) -> Self {
        let (sender, chunks) = mpsc::channel(1);
        // The reader has it before it asks, and nothing after.
        let _ = sender.try_send(Ok(bytes));
        Self { chunks }
    }

    /// Read a transport stream into a new body, keeping what is read for
    /// another as `reads` says, when it says.
    fn read<S>(stream: S, mut keeping: Option<Reads>) -> Self
    where
        S: tokio_stream::Stream<Item = wreq::Result<Bytes>> + Send + 'static,
    {
        let (sender, chunks) = mpsc::channel(Self::QUEUE);
        tokio::spawn(async move {
            let mut stream = std::pin::pin!(stream);
            // What is kept for another: all of it, or none.
            let (mut kept, mut whole) = (Vec::new(), true);
            loop {
                let Some(chunk) = stream.next().await else {
                    break;
                };
                let chunk = chunk.map_err(|error| NetError::from_wreq(&error));
                if let (Some(reads), Ok(data)) = (&keeping, &chunk)
                    && whole
                    && (reads.wanted)(data.len())
                {
                    if kept.len() + data.len() <= reads.limit {
                        kept.extend_from_slice(data);
                    } else {
                        whole = false;
                        kept.clear();
                    }
                }
                let abandoned = sender.send(chunk.clone()).await.is_err();
                let ended = if abandoned {
                    // Nobody reads the rest, so there is no rest.
                    Some(NetError::new(ErrorKind::Body, "the response was abandoned"))
                } else if let Err(error) = &chunk {
                    Some(error.clone())
                } else {
                    None
                };
                if let Some(ended) = ended {
                    if let Some(reads) = keeping.take() {
                        (reads.done)(Kept::Failed(ended));
                    }
                    return;
                }
            }
            if let Some(reads) = keeping.take() {
                (reads.done)(if whole {
                    Kept::Whole(Bytes::from(kept))
                } else {
                    Kept::TooLarge
                });
            }
        });
        Self { chunks }
    }

    /// The same body, with its watch told of its end before the reader is.
    fn watched(mut self, mut watched: Watched) -> Self {
        let (sender, chunks) = mpsc::channel(Self::QUEUE);
        tokio::spawn(async move {
            let (mut kept, mut whole) = (Vec::new(), true);
            // A reader who has seen enough, of an error page say, does not
            // keep the watch from the rest, if that is short.
            let mut left = None;
            loop {
                let next = match left {
                    None => tokio::select! {
                        next = self.chunk() => next,
                        () = sender.closed() => {
                            left = Some(tokio::time::Instant::now() + PATIENCE);
                            continue;
                        }
                    },
                    Some(until) => match tokio::time::timeout_at(until, self.chunk()).await {
                        Ok(next) => next,
                        Err(_) => return,
                    },
                };
                let chunk = match next {
                    None => break,
                    Some(Ok(chunk)) => chunk,
                    Some(Err(error)) => {
                        watched.tell(Ending::Failed(&error));
                        let _ = sender.send(Err(error)).await;
                        return;
                    }
                };
                if whole && kept.len() + chunk.len() <= MAX_WATCHED {
                    kept.extend_from_slice(&chunk);
                } else {
                    whole = false;
                    kept = Vec::new();
                }
                if left.is_none() && sender.send(Ok(chunk)).await.is_err() {
                    left = Some(tokio::time::Instant::now() + PATIENCE);
                }
                if left.is_some() && (!whole || kept.len() > MAX_UNREAD) {
                    return;
                }
            }
            let kept = Bytes::from(kept);
            watched.tell(Ending::Finished(whole.then_some(&kept)));
        });
        Self { chunks }
    }

    /// The next chunk, or `None` once the body is complete.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, NetError>> {
        self.chunks.recv().await
    }

    /// The rest of the body, refusing more than `limit` bytes.
    pub async fn read_to_end(&mut self, limit: Option<usize>) -> Result<Vec<u8>, NetError> {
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

/// A response head: what there is of a response before its body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub url: String,
    pub http_version: &'static str,
}

impl Head {
    /// The first value of `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Replace every value of `name` with `value`.
    pub fn set_header(&mut self, name: &str, value: impl Into<String>) {
        self.headers
            .retain(|(key, _)| !key.eq_ignore_ascii_case(name));
        self.headers.push((name.to_owned(), value.into()));
    }
}

/// A response head and its body.
pub struct Response {
    head: Head,
    body: Body,
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.head.status)
            .field("url", &self.head.url)
            .field("http_version", &self.head.http_version)
            .finish_non_exhaustive()
    }
}

impl Response {
    /// The response the transport gave, keeping what its body reads for
    /// another as `reads` says of its head.
    pub(crate) fn from_wreq(
        response: wreq::Response,
        reads: impl FnOnce(&Head) -> Option<Reads>,
    ) -> Self {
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
        let head = Head {
            status,
            headers,
            url,
            http_version,
        };
        let body = match reads(&head) {
            None => Body::pump(response.bytes_stream()),
            Some(reads) => Body::read(response.bytes_stream(), Some(reads)),
        };
        Self { head, body }
    }

    /// A response as it was kept: the head, and a body that is whole.
    pub(crate) fn from_kept(head: Head, body: Bytes) -> Self {
        Self {
            head,
            body: Body::whole(body),
        }
    }

    /// The same response, whose watch hears how its body ends.
    pub(crate) fn watched(self, watched: Watched) -> Self {
        Self {
            head: self.head,
            body: self.body.watched(watched),
        }
    }

    pub fn status(&self) -> u16 {
        self.head.status
    }

    /// `true` for 2xx.
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status())
    }

    /// Every header, by lower-cased name, in the order they arrived.
    pub fn headers(&self) -> &[(String, String)] {
        &self.head.headers
    }

    /// The first value of `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.header(name)
    }

    /// The URL the response came from, after redirects.
    pub fn url(&self) -> &str {
        &self.head.url
    }

    /// `"1.1"`, `"2"` or `"3"`.
    pub fn http_version(&self) -> &'static str {
        self.head.http_version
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
    pub async fn bytes(mut self, limit: Option<usize>) -> Result<Vec<u8>, NetError> {
        self.body.read_to_end(limit).await
    }
}
