//! Calls to a full node with gRPC-Web, which works over plain HTTP requests
//! and so from a browser.

use anyhow::{Context, Result, bail, ensure};
use futures::future::LocalBoxFuture;
use prost::Message;

/// The content type of the requests.
pub const CONTENT_TYPE: &str = "application/grpc-web+proto";

/// The reply to an HTTP request.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    /// The HTTP status code.
    pub status: u16,
    /// The `grpc-status` and `grpc-message` headers, if any: a failed call may
    /// have its outcome there, without a body.
    pub grpc_status: Option<String>,
    pub grpc_message: Option<String>,
    pub body: Vec<u8>,
}

/// Sends HTTP POST requests, with [`CONTENT_TYPE`].
pub trait Transport {
    fn post(&self, url: String, body: Vec<u8>) -> LocalBoxFuture<'_, Result<Reply>>;
}

/// A call that the node answered with an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub code: u32,
    pub message: String,
}

impl Status {
    /// gRPC's `NOT_FOUND`.
    pub const NOT_FOUND: u32 = 5;
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (gRPC code {})", self.message, self.code)
    }
}

impl std::error::Error for Status {}

/// Marks a frame with trailers rather than a message.
const TRAILERS: u8 = 0x80;

/// Calls `method` (`package.Service/Method`) of the node at `url`.
pub(crate) async fn call<Q: Message, A: Message + Default>(
    transport: &dyn Transport,
    url: &str,
    method: &str,
    request: &Q,
) -> Result<A> {
    let message = request.encode_to_vec();
    let mut body = vec![0];
    body.extend(u32::try_from(message.len())?.to_be_bytes());
    body.extend(message);
    let url = format!("{}/{method}", url.trim_end_matches('/'));
    let reply = transport.post(url, body).await?;
    let answer = parse(&reply).with_context(|| format!("calling {method}"))?;
    A::decode(answer).with_context(|| format!("decoding the reply of {method}"))
}

/// The message in the reply to a call.
fn parse(reply: &Reply) -> Result<&[u8]> {
    if let Some(code) = &reply.grpc_status {
        check(code, reply.grpc_message.as_deref().unwrap_or_default())?;
    }
    ensure!(
        reply.status == 200,
        "the node answered with HTTP status {}",
        reply.status
    );
    let mut rest = reply.body.as_slice();
    let mut message = None;
    while let Some((head, tail)) = rest.split_first_chunk::<5>() {
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let (frame, tail) = tail
            .split_at_checked(len)
            .context("the node's reply is cut short")?;
        rest = tail;
        match head[0] {
            0 => {
                ensure!(message.is_none(), "several messages in one reply");
                message = Some(frame);
            }
            TRAILERS => {
                let text = std::str::from_utf8(frame).context("bad trailers")?;
                let value = |name: &str| {
                    text.lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
                        .map(|(_, v)| v.trim())
                };
                let code = value("grpc-status").context("the reply has no status")?;
                check(code, value("grpc-message").unwrap_or_default())?;
                return message.context("the reply has no message");
            }
            flags => bail!("a frame with unknown flags {flags:#x}"),
        }
    }
    bail!("the node's reply is cut short")
}

fn check(code: &str, message: &str) -> Result<()> {
    let code: u32 = code.parse().context("bad gRPC status")?;
    if code == 0 {
        return Ok(());
    }
    let message = unescape(message);
    Err(Status { code, message }.into())
}

/// Undoes the percent-encoding of `grpc-message`.
fn unescape(s: &str) -> String {
    let mut out = Vec::new();
    let mut rest = s.as_bytes();
    while let Some((&c, tail)) = rest.split_first() {
        let escaped = (c == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match escaped {
            Some(b) => {
                out.push(b);
                rest = &tail[2..];
            }
            None => {
                out.push(c);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(flags: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![flags];
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
        out
    }

    fn reply(body: Vec<u8>) -> Reply {
        Reply {
            status: 200,
            body,
            ..Reply::default()
        }
    }

    #[test]
    fn reads_replies() {
        let ok = [frame(0, b"abc"), frame(TRAILERS, b"grpc-status:0\r\n")].concat();
        assert_eq!(parse(&reply(ok.clone())).unwrap(), b"abc");
        assert!(parse(&reply(ok[..ok.len() - 1].to_vec())).is_err());
        assert!(parse(&reply(frame(0, b"abc"))).is_err());

        let bad = frame(TRAILERS, b"grpc-status: 5\r\ngrpc-message: no%20such\r\n");
        let e = parse(&reply(bad)).unwrap_err();
        let status = e.downcast_ref::<Status>().unwrap();
        assert_eq!((status.code, status.message.as_str()), (5, "no such"));

        let in_headers = Reply {
            grpc_status: Some("3".to_owned()),
            ..reply(vec![])
        };
        assert!(parse(&in_headers).unwrap_err().is::<Status>());
    }

    #[test]
    fn unescapes() {
        assert_eq!(unescape("a%20b%C3%A9 100%"), "a bé 100%");
    }
}
