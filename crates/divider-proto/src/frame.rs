//! Binary framing: `u32 len | u8 kind | u32 channel | payload`, big-endian,
//! where `len` counts the payload only.

use std::collections::VecDeque;
use std::fmt;

/// Header bytes before every payload.
pub const HEADER_LEN: usize = 9;
/// Largest accepted payload. Larger frames are a protocol error, so a
/// corrupt length cannot make a peer allocate unbounded memory.
pub const MAX_PAYLOAD: usize = 1024 * 1024;
/// Output and snapshot data are split into chunks of at most this size, so
/// one busy terminal cannot hold the single stream for long.
pub const CHUNK: usize = 64 * 1024;

const KIND_CONTROL: u8 = 1;
const KIND_OUTPUT: u8 = 2;
const KIND_INPUT: u8 = 3;
const KIND_ACK: u8 = 4;
const KIND_PING: u8 = 5;
const KIND_PONG: u8 = 6;
const KIND_SNAPSHOT: u8 = 7;
const KIND_STREAM_OPEN: u8 = 8;
const KIND_STREAM_DATA: u8 = 9;
const KIND_STREAM_CREDIT: u8 = 10;
const KIND_STREAM_CLOSE: u8 = 11;

/// One protocol frame. `channel` identifies an attachment; control and
/// ping frames use channel 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A JSON-RPC 2.0 message (UTF-8 JSON).
    Control(Vec<u8>),
    /// Terminal output starting at stream position `seq`.
    Output {
        channel: u32,
        seq: u64,
        data: Vec<u8>,
    },
    /// Keyboard input for the attached session, delivered unchanged.
    Input { channel: u32, data: Vec<u8> },
    /// The receiver consumed output up to stream position `seq` (credit).
    Ack { channel: u32, seq: u64 },
    /// Liveness probe; the peer answers with `Pong` carrying the same token.
    Ping(u64),
    /// Answer to `Ping`.
    Pong(u64),
    /// A chunk of a screen snapshot equal to the stream up to `seq`.
    /// Chunks are concatenated until `last`.
    Snapshot {
        channel: u32,
        seq: u64,
        last: bool,
        data: Vec<u8>,
    },
    /// Opens byte stream `stream` (protocol 2, capability `streams`):
    /// `window` is the opener's receive window, `header` the JSON
    /// `{"kind", "params"}`.
    StreamOpen {
        stream: u32,
        window: u32,
        header: Vec<u8>,
    },
    /// Stream bytes (1–64 KiB), within the credit the receiver granted.
    StreamData { stream: u32, data: Vec<u8> },
    /// The receiver grants `grant` more bytes of stream data.
    StreamCredit { stream: u32, grant: u32 },
    /// Ends one direction (`code` END) or aborts the whole stream.
    StreamClose {
        stream: u32,
        code: u8,
        message: Vec<u8>,
    },
}

/// A malformed frame. The connection cannot be resynchronised after one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    TooLarge(usize),
    UnknownKind(u8),
    Truncated(u8),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(n) => write!(f, "frame payload of {n} bytes exceeds {MAX_PAYLOAD}"),
            Self::UnknownKind(k) => write!(f, "unknown frame kind {k}"),
            Self::Truncated(k) => write!(f, "payload too short for frame kind {k}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// A frame's encoding pieces: kind, channel, then the optional u64, u32
/// and byte fields, then the data.
type Parts<'a> = (u8, u32, Option<u64>, Option<u32>, Option<u8>, &'a [u8]);

impl Frame {
    /// Appends the encoded frame to `out`; a payload over [`MAX_PAYLOAD`] is
    /// an error and leaves `out` unchanged (data senders chunk first).
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), FrameError> {
        // After the header: an optional u64 (position or token), an
        // optional u32 (window or grant), an optional flag/code byte.
        let (kind, channel, num, num32, flag, data): Parts<'_> = match self {
            Self::Control(json) => (KIND_CONTROL, 0, None, None, None, json),
            Self::Output { channel, seq, data } => {
                (KIND_OUTPUT, *channel, Some(*seq), None, None, data)
            }
            Self::Input { channel, data } => (KIND_INPUT, *channel, None, None, None, data),
            Self::Ack { channel, seq } => (KIND_ACK, *channel, Some(*seq), None, None, &[]),
            Self::Ping(token) => (KIND_PING, 0, Some(*token), None, None, &[]),
            Self::Pong(token) => (KIND_PONG, 0, Some(*token), None, None, &[]),
            Self::Snapshot {
                channel,
                seq,
                last,
                data,
            } => (
                KIND_SNAPSHOT,
                *channel,
                Some(*seq),
                None,
                Some(u8::from(*last)),
                data,
            ),
            Self::StreamOpen {
                stream,
                window,
                header,
            } => (KIND_STREAM_OPEN, *stream, None, Some(*window), None, header),
            Self::StreamData { stream, data } => {
                (KIND_STREAM_DATA, *stream, None, None, None, data)
            }
            Self::StreamCredit { stream, grant } => {
                (KIND_STREAM_CREDIT, *stream, None, Some(*grant), None, &[])
            }
            Self::StreamClose {
                stream,
                code,
                message,
            } => (KIND_STREAM_CLOSE, *stream, None, None, Some(*code), message),
        };
        let len = 8 * usize::from(num.is_some())
            + 4 * usize::from(num32.is_some())
            + usize::from(flag.is_some())
            + data.len();
        if len > MAX_PAYLOAD {
            return Err(FrameError::TooLarge(len));
        }
        out.extend_from_slice(&(len as u32).to_be_bytes());
        out.push(kind);
        out.extend_from_slice(&channel.to_be_bytes());
        if let Some(n) = num {
            out.extend_from_slice(&n.to_be_bytes());
        }
        if let Some(n) = num32 {
            out.extend_from_slice(&n.to_be_bytes());
        }
        if let Some(f) = flag {
            out.push(f);
        }
        out.extend_from_slice(data);
        Ok(())
    }

    /// Frame kinds protocol 1 does not define (never sent to protocol-1
    /// peers).
    pub fn is_v2(&self) -> bool {
        matches!(
            self,
            Self::StreamOpen { .. }
                | Self::StreamData { .. }
                | Self::StreamCredit { .. }
                | Self::StreamClose { .. }
        )
    }

    /// The frame encoded into a new buffer.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FrameError> {
        let mut out = Vec::new();
        self.encode(&mut out)?;
        Ok(out)
    }

    /// Decodes one frame from the front of `buf`. Returns the frame and the
    /// number of bytes it used, or `None` when `buf` holds no full frame yet.
    pub fn decode(buf: &[u8]) -> Result<Option<(Frame, usize)>, FrameError> {
        if buf.len() < HEADER_LEN {
            return Ok(None);
        }
        let len = u32::from_be_bytes(buf[0..4].try_into().expect("4 bytes")) as usize;
        if len > MAX_PAYLOAD {
            return Err(FrameError::TooLarge(len));
        }
        let kind = buf[4];
        if !(KIND_CONTROL..=KIND_STREAM_CLOSE).contains(&kind) {
            return Err(FrameError::UnknownKind(kind));
        }
        if buf.len() < HEADER_LEN + len {
            return Ok(None);
        }
        let channel = u32::from_be_bytes(buf[5..9].try_into().expect("4 bytes"));
        let p = &buf[HEADER_LEN..HEADER_LEN + len];
        let u64_at = |at: usize| -> Result<u64, FrameError> {
            p.get(at..at + 8)
                .map(|b| u64::from_be_bytes(b.try_into().expect("8 bytes")))
                .ok_or(FrameError::Truncated(kind))
        };
        let u32_at = |at: usize| -> Result<u32, FrameError> {
            p.get(at..at + 4)
                .map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")))
                .ok_or(FrameError::Truncated(kind))
        };
        let frame = match kind {
            KIND_CONTROL => Frame::Control(p.to_vec()),
            KIND_OUTPUT => Frame::Output {
                channel,
                seq: u64_at(0)?,
                data: p[8..].to_vec(),
            },
            KIND_INPUT => Frame::Input {
                channel,
                data: p.to_vec(),
            },
            KIND_ACK => Frame::Ack {
                channel,
                seq: u64_at(0)?,
            },
            KIND_PING => Frame::Ping(u64_at(0)?),
            KIND_PONG => Frame::Pong(u64_at(0)?),
            KIND_STREAM_OPEN => Frame::StreamOpen {
                stream: channel,
                window: u32_at(0)?,
                header: p[4..].to_vec(),
            },
            KIND_STREAM_DATA => Frame::StreamData {
                stream: channel,
                data: p.to_vec(),
            },
            KIND_STREAM_CREDIT => Frame::StreamCredit {
                stream: channel,
                grant: u32_at(0)?,
            },
            KIND_STREAM_CLOSE => Frame::StreamClose {
                stream: channel,
                code: *p.first().ok_or(FrameError::Truncated(kind))?,
                message: p[1..].to_vec(),
            },
            _ => {
                let seq = u64_at(0)?;
                let last = *p.get(8).ok_or(FrameError::Truncated(kind))? != 0;
                Frame::Snapshot {
                    channel,
                    seq,
                    last,
                    data: p[9..].to_vec(),
                }
            }
        };
        Ok(Some((frame, HEADER_LEN + len)))
    }
}

/// Send priority on the single stream; lower drains first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    /// JSON-RPC requests/responses and pings.
    Control = 0,
    /// Keyboard input and resizes.
    Input = 1,
    /// Output of terminals the client shows.
    Visible = 2,
    /// Output of terminals the client keeps but does not show.
    Background = 3,
    /// Stream data (protocol 2): below every terminal frame.
    Bulk = 4,
}

/// Encoded frames waiting to be written, drained by [`Priority`] and FIFO
/// within one priority (so one attachment's frames never reorder).
#[derive(Debug, Default)]
pub struct SendQueue {
    queues: [VecDeque<Vec<u8>>; 5],
    bytes: usize,
}

impl SendQueue {
    pub fn push(&mut self, priority: Priority, frame: Vec<u8>) {
        self.bytes += frame.len();
        self.queues[priority as usize].push_back(frame);
    }

    pub fn pop(&mut self) -> Option<Vec<u8>> {
        let frame = self.queues.iter_mut().find_map(VecDeque::pop_front)?;
        self.bytes -= frame.len();
        Some(frame)
    }

    /// Bytes queued across all priorities.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn is_empty(&self) -> bool {
        self.bytes == 0 && self.queues.iter().all(VecDeque::is_empty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_kinds() -> Vec<Frame> {
        vec![
            Frame::Control(br#"{"jsonrpc":"2.0","method":"x"}"#.to_vec()),
            Frame::Output {
                channel: 7,
                seq: u64::MAX - 3,
                data: vec![0, 1, 0xff, b'\n'],
            },
            Frame::Output {
                channel: 1,
                seq: 0,
                data: vec![],
            },
            Frame::Input {
                channel: 3,
                data: b"\x1c\x1c".to_vec(),
            },
            Frame::Ack {
                channel: 9,
                seq: 12345,
            },
            Frame::Ping(1),
            Frame::Pong(u64::MAX),
            Frame::Snapshot {
                channel: 2,
                seq: 99,
                last: true,
                data: b"\x1bc".to_vec(),
            },
            Frame::Snapshot {
                channel: 2,
                seq: 99,
                last: false,
                data: vec![],
            },
            Frame::StreamOpen {
                stream: 1 << 31,
                window: 256 * 1024,
                header: br#"{"kind":"test.echo","params":null}"#.to_vec(),
            },
            Frame::StreamData {
                stream: 5,
                data: vec![0xff; 3],
            },
            Frame::StreamCredit {
                stream: 5,
                grant: u32::MAX,
            },
            Frame::StreamClose {
                stream: 5,
                code: 2,
                message: b"credit exceeded".to_vec(),
            },
            Frame::StreamClose {
                stream: 6,
                code: 0,
                message: vec![],
            },
        ]
    }

    #[test]
    fn round_trip_every_kind() {
        for frame in all_kinds() {
            let bytes = frame.to_bytes().unwrap();
            assert_eq!(Frame::decode(&bytes), Ok(Some((frame, bytes.len()))));
        }
    }

    #[test]
    fn decodes_concatenated_stream_split_anywhere() {
        let frames = all_kinds();
        let mut stream = Vec::new();
        for f in &frames {
            f.encode(&mut stream).unwrap();
        }
        for split in 0..stream.len() {
            let mut buf = stream[..split].to_vec();
            let mut got = Vec::new();
            let feed = |buf: &mut Vec<u8>, got: &mut Vec<Frame>| {
                while let Some((f, used)) = Frame::decode(buf).unwrap() {
                    got.push(f);
                    buf.drain(..used);
                }
            };
            feed(&mut buf, &mut got);
            buf.extend_from_slice(&stream[split..]);
            feed(&mut buf, &mut got);
            assert_eq!(got, frames, "split at {split}");
            assert!(buf.is_empty());
        }
    }

    #[test]
    fn header_only_is_incomplete() {
        let bytes = Frame::Ping(5).to_bytes().unwrap();
        for end in 0..bytes.len() {
            assert_eq!(Frame::decode(&bytes[..end]), Ok(None));
        }
    }

    #[test]
    fn rejects_oversized_unknown_and_truncated() {
        let mut big = ((MAX_PAYLOAD + 1) as u32).to_be_bytes().to_vec();
        big.extend_from_slice(&[KIND_INPUT, 0, 0, 0, 1]);
        assert_eq!(
            Frame::decode(&big),
            Err(FrameError::TooLarge(MAX_PAYLOAD + 1))
        );

        let unknown = [0, 0, 0, 0, 42, 0, 0, 0, 0];
        assert_eq!(Frame::decode(&unknown), Err(FrameError::UnknownKind(42)));
        let next = [0, 0, 0, 0, KIND_STREAM_CLOSE + 1, 0, 0, 0, 0];
        assert_eq!(
            Frame::decode(&next),
            Err(FrameError::UnknownKind(KIND_STREAM_CLOSE + 1))
        );
        for kind in [KIND_STREAM_OPEN, KIND_STREAM_CREDIT, KIND_STREAM_CLOSE] {
            let short = [0, 0, 0, 0, kind, 0, 0, 0, 1];
            assert_eq!(Frame::decode(&short), Err(FrameError::Truncated(kind)));
        }
        let zero = [0, 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(Frame::decode(&zero), Err(FrameError::UnknownKind(0)));

        let short_ack = [0, 0, 0, 2, KIND_ACK, 0, 0, 0, 1, 0, 0];
        assert_eq!(
            Frame::decode(&short_ack),
            Err(FrameError::Truncated(KIND_ACK))
        );
        let short_snapshot = [&[0, 0, 0, 8, KIND_SNAPSHOT, 0, 0, 0, 1][..], &[0; 8]].concat();
        assert_eq!(
            Frame::decode(&short_snapshot),
            Err(FrameError::Truncated(KIND_SNAPSHOT))
        );
    }

    #[test]
    fn max_payload_is_accepted() {
        let frame = Frame::Input {
            channel: 1,
            data: vec![b'x'; MAX_PAYLOAD],
        };
        let bytes = frame.to_bytes().unwrap();
        assert_eq!(Frame::decode(&bytes).unwrap().unwrap().1, bytes.len());
    }

    #[test]
    fn oversized_payload_is_an_error_not_a_panic() {
        let frame = Frame::Control(vec![b' '; MAX_PAYLOAD + 1]);
        let mut out = vec![1, 2];
        assert_eq!(
            frame.encode(&mut out),
            Err(FrameError::TooLarge(MAX_PAYLOAD + 1))
        );
        assert_eq!(out, vec![1, 2]);
        let snapshot = Frame::Snapshot {
            channel: 1,
            seq: 0,
            last: true,
            data: vec![0; MAX_PAYLOAD - 8],
        };
        assert_eq!(
            snapshot.to_bytes(),
            Err(FrameError::TooLarge(MAX_PAYLOAD + 1))
        );
    }

    #[test]
    fn queue_drains_by_priority_then_fifo() {
        let mut q = SendQueue::default();
        q.push(Priority::Bulk, vec![5]);
        q.push(Priority::Background, vec![4]);
        q.push(Priority::Visible, vec![3]);
        q.push(Priority::Visible, vec![33]);
        q.push(Priority::Input, vec![2]);
        q.push(Priority::Control, vec![1]);
        assert_eq!(q.bytes(), 6);
        let order: Vec<_> = std::iter::from_fn(|| q.pop()).collect();
        assert_eq!(
            order,
            vec![vec![1], vec![2], vec![3], vec![33], vec![4], vec![5]]
        );
        assert!(q.is_empty());
        assert_eq!(q.bytes(), 0);
    }
}
