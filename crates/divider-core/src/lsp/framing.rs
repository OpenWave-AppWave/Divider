//! LSP's `Content-Length` framing on a server's pipes (base protocol):
//! header names case-insensitive, `Content-Type` and unknown headers
//! ignored, bodies capped at `LSP_MESSAGE_MAX` (a larger body is skipped).

use std::io;

use divider_proto::lsp::LSP_MESSAGE_MAX;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// Longest header line accepted.
const HEADER_LINE_MAX: u64 = 8 * 1024;

/// What the reader found.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Message(Vec<u8>),
    /// A body over the cap, skipped; its length.
    Oversize(usize),
}

fn bad(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The next message; `None` at a clean end of input.
pub async fn read<R: AsyncBufRead + Unpin>(r: &mut R) -> io::Result<Option<Read>> {
    let mut length: Option<usize> = None;
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        let n = (&mut *r)
            .take(HEADER_LINE_MAX)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            return if first && length.is_none() {
                Ok(None)
            } else {
                Err(bad("input ended inside a header"))
            };
        }
        first = false;
        if line.last() != Some(&b'\n') {
            return Err(bad("header line too long"));
        }
        let text = std::str::from_utf8(&line).map_err(|_| bad("header is not UTF-8"))?;
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            break;
        }
        let (name, value) = text
            .split_once(':')
            .ok_or_else(|| bad(format!("malformed header {text:?}")))?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| bad(format!("bad Content-Length {value:?}")))?,
            );
        }
    }
    let length = length.ok_or_else(|| bad("no Content-Length"))?;
    if length > LSP_MESSAGE_MAX {
        let skipped =
            tokio::io::copy(&mut (&mut *r).take(length as u64), &mut tokio::io::sink()).await?;
        if skipped < length as u64 {
            return Err(bad("input ended inside a message"));
        }
        return Ok(Some(Read::Oversize(length)));
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).await?;
    Ok(Some(Read::Message(body)))
}

/// `body` framed for a server's stdin.
pub fn encode(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, BufReader};

    async fn read_all(chunks: Vec<Vec<u8>>) -> Vec<io::Result<Option<Read>>> {
        let (mut w, r) = tokio::io::duplex(64);
        tokio::spawn(async move {
            for c in chunks {
                w.write_all(&c).await.unwrap();
                tokio::task::yield_now().await;
            }
        });
        let mut r = BufReader::new(r);
        let mut out = Vec::new();
        loop {
            let x = read(&mut r).await;
            let end = !matches!(x, Ok(Some(_)));
            out.push(x);
            if end {
                return out;
            }
        }
    }

    fn msg(r: &io::Result<Option<Read>>) -> &[u8] {
        match r {
            Ok(Some(Read::Message(m))) => m,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn split_headers_and_several_messages() {
        let mut all = encode(b"{\"a\":1}");
        all.extend(
            b"content-length: 2\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}",
        );
        all.extend(encode("{\"ż\":2}".as_bytes()));
        // One byte at a time, then all at once.
        let r = read_all(all.iter().map(|b| vec![*b]).collect()).await;
        assert_eq!(msg(&r[0]), b"{\"a\":1}");
        assert_eq!(msg(&r[1]), b"{}");
        assert_eq!(msg(&r[2]), "{\"ż\":2}".as_bytes());
        assert!(matches!(r[3], Ok(None)));
        let r = read_all(vec![all]).await;
        assert_eq!(r.len(), 4);
    }

    #[tokio::test]
    async fn malformed_partial_and_oversize() {
        let r = read_all(vec![b"Content-Length 3\r\n\r\nabc".to_vec()]).await;
        assert!(r[0].is_err());
        let r = read_all(vec![b"X-Other: 1\r\n\r\n".to_vec()]).await;
        assert!(r[0].is_err(), "no length");
        let r = read_all(vec![b"Content-Length: 10\r\n\r\nabc".to_vec()]).await;
        assert!(r[0].is_err(), "partial body");
        let r = read_all(vec![b"Content-Length: 1".to_vec()]).await;
        assert!(r[0].is_err(), "ended in header");
        let big = LSP_MESSAGE_MAX + 1;
        let mut all = format!("Content-Length: {big}\r\n\r\n").into_bytes();
        all.resize(all.len() + big, b' ');
        all.extend(encode(b"{}"));
        let r = read_all(vec![all]).await;
        assert!(matches!(r[0], Ok(Some(Read::Oversize(n))) if n == big));
        assert_eq!(msg(&r[1]), b"{}", "the stream stays in sync");
    }
}
