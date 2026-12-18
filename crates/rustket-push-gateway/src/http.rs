//! Inbound HTTP/1.1: one request per connection, answered with `Connection: close`.
//!
//! A deliberately small server on `httparse`: the request head is bounded in size,
//! header count and time; a body needs `Content-Length` (no chunked bodies) and is
//! read only when the handler asks for it, up to a limit and within a time.

use std::future::Future;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::clock::Clock;
use crate::config::peer_allowed;
use crate::decision::{Fixed, Reply};
use crate::gateway::Gateway;
use crate::limits::{
    ANSWER_WRITE_TIMEOUT, LINGER, MAX_BODY_BYTES, MAX_HEAD_BYTES, MAX_HEADERS, REFUSAL_REPORT_SECS,
};

/// A parsed request head. No `Debug`: the path holds the secret and the header the
/// server's credential.
pub struct Head {
    pub method: String,
    pub path: String,
    /// The `Authorization` value as received, trailing white space included.
    pub authorization: Option<Vec<u8>>,
    pub content_length: Option<u64>,
    pub chunked: bool,
    pub expect_continue: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    /// The client closed or sent nothing usable before the head ended.
    Closed,
    TooLarge,
    Malformed,
}

/// Reads one request head. Bytes after it stay in `buf` from the returned offset.
pub async fn read_head<R: AsyncRead + Unpin>(
    io: &mut R,
    buf: &mut Vec<u8>,
) -> Result<(Head, usize), HeadError> {
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(parsed) = try_parse(buf)? {
            return Ok(parsed);
        }
        if buf.len() >= MAX_HEAD_BYTES {
            return Err(HeadError::TooLarge);
        }
        let want = chunk.len().min(MAX_HEAD_BYTES + 1 - buf.len());
        let n = io
            .read(&mut chunk[..want])
            .await
            .map_err(|_| HeadError::Closed)?;
        if n == 0 {
            return Err(HeadError::Closed);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn try_parse(buf: &[u8]) -> Result<Option<(Head, usize)>, HeadError> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut req = httparse::Request::new(&mut headers);
    let len = match req.parse(buf) {
        Ok(httparse::Status::Complete(len)) => len,
        Ok(httparse::Status::Partial) => {
            return if buf.len() > MAX_HEAD_BYTES {
                Err(HeadError::TooLarge)
            } else {
                Ok(None)
            };
        }
        Err(httparse::Error::TooManyHeaders) => return Err(HeadError::TooLarge),
        Err(_) => return Err(HeadError::Malformed),
    };
    if len > MAX_HEAD_BYTES {
        return Err(HeadError::TooLarge);
    }
    let method = req.method.ok_or(HeadError::Malformed)?.to_string();
    let path = req.path.ok_or(HeadError::Malformed)?.to_string();
    let mut head = Head {
        method,
        path,
        authorization: None,
        content_length: None,
        chunked: false,
        expect_continue: false,
    };
    let base = buf.as_ptr() as usize;
    for h in req.headers.iter() {
        if h.name.eq_ignore_ascii_case("authorization") {
            if head.authorization.is_some() {
                return Err(HeadError::Malformed);
            }
            // httparse drops trailing white space from a value; the relay forwards the
            // value exactly as it came (`Bearer ` with an empty token stays so).
            let start = h.value.as_ptr() as usize - base;
            let mut end = start + h.value.len();
            while end < len && (buf[end] == b' ' || buf[end] == b'\t') {
                end += 1;
            }
            head.authorization = Some(buf[start..end].to_vec());
        } else if h.name.eq_ignore_ascii_case("content-length") {
            if head.content_length.is_some()
                || h.value.is_empty()
                || !h.value.iter().all(u8::is_ascii_digit)
            {
                return Err(HeadError::Malformed);
            }
            let n = h.value.iter().try_fold(0u64, |acc, d| {
                acc.checked_mul(10)?.checked_add(u64::from(d - b'0'))
            });
            head.content_length = Some(n.unwrap_or(u64::MAX));
        } else if h.name.eq_ignore_ascii_case("transfer-encoding") {
            head.chunked = true;
        } else if h.name.eq_ignore_ascii_case("expect") {
            head.expect_continue = h.value.eq_ignore_ascii_case(b"100-continue");
        }
    }
    Ok(Some((head, len)))
}

#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    TooLarge,
    LengthRequired,
    Timeout,
    Closed,
}

/// The request body, read on demand.
pub struct Body<'a, S> {
    io: &'a mut S,
    buffered: Vec<u8>,
    content_length: Option<u64>,
    chunked: bool,
    expect_continue: bool,
    /// Whether all of the body was read (nothing left to drain).
    pub(crate) complete: bool,
}

impl<'a, S: AsyncRead + AsyncWrite + Unpin> Body<'a, S> {
    pub fn new(io: &'a mut S, head: &Head, buffered: Vec<u8>) -> Self {
        let complete = head.content_length.unwrap_or(0) == 0 && !head.chunked;
        Self {
            io,
            buffered,
            content_length: head.content_length,
            chunked: head.chunked,
            expect_continue: head.expect_continue,
            complete,
        }
    }

    /// Reads the whole body if it is at most `limit` bytes, within `time`. A body over
    /// the limit is refused before any of it is read.
    pub async fn read(&mut self, limit: usize, time: Duration) -> Result<Vec<u8>, BodyError> {
        if self.chunked {
            return Err(BodyError::LengthRequired);
        }
        let Some(len) = self.content_length else {
            return Err(BodyError::LengthRequired);
        };
        if len > limit as u64 {
            return Err(BodyError::TooLarge);
        }
        let len = len as usize;
        let read = async {
            if self.expect_continue && self.buffered.is_empty() {
                self.io
                    .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                    .await
                    .map_err(|_| BodyError::Closed)?;
            }
            let mut body = std::mem::take(&mut self.buffered);
            body.truncate(len);
            let mut chunk = [0u8; 8192];
            while body.len() < len {
                let want = chunk.len().min(len - body.len());
                let n = self
                    .io
                    .read(&mut chunk[..want])
                    .await
                    .map_err(|_| BodyError::Closed)?;
                if n == 0 {
                    return Err(BodyError::Closed);
                }
                body.extend_from_slice(&chunk[..n]);
            }
            Ok(body)
        };
        let body = tokio::time::timeout(time, read)
            .await
            .map_err(|_| BodyError::Timeout)??;
        self.complete = true;
        Ok(body)
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

/// The bytes of an answer.
pub fn encode(reply: &Reply) -> Vec<u8> {
    let status = reply.status();
    // A status outside 100..=999 cannot be written; reqwest never yields one.
    let status = if (100..=999).contains(&status) {
        status
    } else {
        502
    };
    let mut out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason(status),
        reply.body().len()
    );
    if let Some(ct) = reply.content_type()
        && ct.bytes().all(|b| (0x20..0x7f).contains(&b))
    {
        out.push_str("Content-Type: ");
        out.push_str(ct);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    out.extend_from_slice(reply.body());
    out
}

async fn answer(stream: &mut TcpStream, reply: &Reply, drain: bool) {
    let written = tokio::time::timeout(ANSWER_WRITE_TIMEOUT, async {
        stream.write_all(&encode(reply)).await?;
        stream.flush().await?;
        stream.shutdown().await
    })
    .await;
    if !matches!(written, Ok(Ok(()))) {
        return;
    }
    if drain {
        let mut sink = [0u8; 8192];
        let mut left = MAX_BODY_BYTES * 2;
        let _ = tokio::time::timeout(LINGER, async {
            while left > 0 {
                match stream.read(&mut sink).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => left = left.saturating_sub(n),
                }
            }
        })
        .await;
    }
}

async fn serve_connection(
    mut stream: TcpStream,
    gateway: Arc<Gateway>,
    mut force: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    let limits = gateway.limits().clone();
    let mut buf = Vec::with_capacity(1024);
    let head =
        tokio::time::timeout(limits.head_read_timeout, read_head(&mut stream, &mut buf)).await;
    let (head, used) = match head {
        Ok(Ok(h)) => h,
        Ok(Err(HeadError::TooLarge)) => {
            answer(
                &mut stream,
                &Reply::fixed_status(Fixed::HeadersTooLarge),
                true,
            )
            .await;
            return;
        }
        Ok(Err(HeadError::Malformed)) => {
            answer(&mut stream, &Reply::fixed_status(Fixed::BadRequest), true).await;
            return;
        }
        // Closed, or the head did not arrive in time: close without an answer.
        Ok(Err(HeadError::Closed)) | Err(_) => return,
    };
    let deadline = Instant::now() + limits.request_deadline;
    let rest = buf.split_off(used);
    let mut body = Body::new(&mut stream, &head, rest);
    // At the end of a stop's grace the request is answered 503 rather than cut.
    let forced = async {
        let _ = force.wait_for(|f| *f).await;
    };
    let (reply, drain) = tokio::select! {
        reply = gateway.handle(&head, &mut body, deadline) => {
            let drain = !body.complete;
            (reply, drain)
        }
        _ = forced => (Reply::fixed_status(Fixed::Unavailable), true),
    };
    answer(&mut stream, &reply, drain).await;
}

/// Counts refusals (peers outside `allow_from`, failed accepts) and logs them at most
/// once per interval, each line naming only the one peer at hand.
struct Refusals {
    clock: Arc<dyn Clock>,
    count: u64,
    last: Option<u64>,
}

impl Refusals {
    fn note(&mut self, what: &'static str, peer: Option<IpAddr>, kind: Option<std::io::ErrorKind>) {
        self.count += 1;
        let now = self.clock.mono();
        if self
            .last
            .is_some_and(|t| now < t.saturating_add(REFUSAL_REPORT_SECS))
        {
            return;
        }
        self.last = Some(now);
        let count = std::mem::take(&mut self.count);
        match (peer, kind) {
            (Some(peer), _) => tracing::warn!(%peer, count, "{what}"),
            (None, Some(kind)) => tracing::warn!(?kind, count, "{what}"),
            (None, None) => tracing::warn!(count, "{what}"),
        }
    }
}

/// Serves until `shutdown` resolves; then stops accepting, lets connections in flight
/// end for at most the grace period, and answers what is left 503.
///
/// A connection slot is taken before `accept()`, so a connection over the cap waits in
/// the listen backlog instead of being reset.
pub async fn serve<F>(listener: TcpListener, gateway: Arc<Gateway>, shutdown: F)
where
    F: Future<Output = ()>,
{
    let limits = gateway.limits().clone();
    let allow = gateway.config().allow_from.clone();
    if let Ok(addr) = listener.local_addr()
        && !addr.ip().is_loopback()
    {
        tracing::warn!(
            "the listen address is not loopback: keep its port reachable by the Rocket.Chat server only"
        );
    }
    let connections = Arc::new(Semaphore::new(limits.max_connections));
    let (force_tx, force_rx) = watch::channel(false);
    let mut refused = Refusals {
        clock: gateway.clock().clone(),
        count: 0,
        last: None,
    };
    let mut failed = Refusals {
        clock: gateway.clock().clone(),
        count: 0,
        last: None,
    };
    let mut tasks = JoinSet::new();
    let mut slot: Option<OwnedSemaphorePermit> = None;
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            permit = connections.clone().acquire_owned(), if slot.is_none() => {
                // The semaphore is never closed.
                slot = permit.ok();
            }
            accepted = listener.accept(), if slot.is_some() => match accepted {
                Ok((stream, peer)) => {
                    if !peer_allowed(allow.as_deref(), peer.ip()) {
                        drop(stream);
                        refused.note("refused a peer outside allow_from", Some(peer.ip().to_canonical()), None);
                        continue;
                    }
                    let Some(permit) = slot.take() else { continue };
                    let gw = gateway.clone();
                    let force = force_rx.clone();
                    tasks.spawn(async move {
                        serve_connection(stream, gw, force).await;
                        drop(permit);
                    });
                }
                Err(e) => {
                    failed.note("accept failed", None, Some(e.kind()));
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
        }
    }
    drop(listener);
    let drained = tokio::time::timeout(limits.shutdown_grace, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            open = tasks.len(),
            "stop: answering requests still in work 503"
        );
        let _ = force_tx.send(true);
        let answered = tokio::time::timeout(ANSWER_WRITE_TIMEOUT + LINGER, async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        if answered.is_err() {
            tasks.abort_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &[u8]) -> Result<Option<(Head, usize)>, HeadError> {
        try_parse(raw)
    }

    #[test]
    fn authorization_keeps_trailing_space() {
        let raw = b"POST /x HTTP/1.1\r\nAuthorization: Bearer \r\nContent-Length: 2\r\n\r\n{}";
        let (h, used) = parse(raw).expect("ok").expect("complete");
        assert_eq!(h.authorization.as_deref(), Some(&b"Bearer "[..]));
        assert_eq!(h.content_length, Some(2));
        assert_eq!(&raw[used..], b"{}");
        let raw = b"POST /x HTTP/1.1\r\nAuthorization: Bearer abc\r\n\r\n";
        let (h, _) = parse(raw).expect("ok").expect("complete");
        assert_eq!(h.authorization.as_deref(), Some(&b"Bearer abc"[..]));
    }

    #[test]
    fn content_length_rules() {
        for bad in [
            &b"POST /x HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n"[..],
            b"POST /x HTTP/1.1\r\nContent-Length: -1\r\n\r\n",
            b"POST /x HTTP/1.1\r\nContent-Length: 1 2\r\n\r\n",
            b"POST /x HTTP/1.1\r\nAuthorization: a\r\nAuthorization: b\r\n\r\n",
        ] {
            assert_eq!(parse(bad).err(), Some(HeadError::Malformed));
        }
        let (h, _) = parse(b"POST /x HTTP/1.1\r\nContent-Length: 99999999999999999999999\r\n\r\n")
            .expect("ok")
            .expect("complete");
        assert_eq!(h.content_length, Some(u64::MAX));
        let (h, _) = parse(b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
            .expect("ok")
            .expect("complete");
        assert!(h.chunked);
    }

    #[test]
    fn head_bounds() {
        assert!(
            parse(b"POST /x HTTP/1.1\r\nA: b\r\n")
                .expect("partial")
                .is_none()
        );
        let mut many = b"GET / HTTP/1.1\r\n".to_vec();
        for i in 0..=MAX_HEADERS {
            many.extend_from_slice(format!("X-{i}: v\r\n").as_bytes());
        }
        many.extend_from_slice(b"\r\n");
        assert_eq!(parse(&many).err(), Some(HeadError::TooLarge));
        let mut big = b"GET / HTTP/1.1\r\nX: ".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_HEAD_BYTES));
        assert_eq!(parse(&big).err(), Some(HeadError::TooLarge));
    }

    #[test]
    fn encode_writes_close_and_length() {
        let r = Reply::ok_text("ok");
        let s = String::from_utf8(encode(&r)).expect("utf8");
        assert!(s.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(s.contains("Content-Length: 2\r\nConnection: close\r\n"));
        assert!(s.ends_with("\r\n\r\nok"));
    }
}
