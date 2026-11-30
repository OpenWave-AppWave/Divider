//! Streaming scan of a session's PTY output (contracts/pty-stream.md):
//! removes OSC 7501 capability probes (the daemon answers them) and reports
//! OSC 7501 status, OSC 133 `A` prompts and RIS. Everything else passes
//! through untouched. Sequences inside DCS/SOS/PM/APC strings are skipped.

use super::osc7501::MAX_SEQUENCE;

/// The daemon's answer to `OSC 7501 ; ?`.
pub const PROBE_ANSWER: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

const PROBE_BODY: &[u8] = b"7501;?";
const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// `OSC 7501 ; ?`: answer it.
    Probe,
    /// `OSC 7501 ; <body>`: a status report (the bytes after `7501;`).
    Report(Vec<u8>),
    /// `OSC 133 ; A`: a shell prompt starts.
    Prompt,
    /// `ESC c`: full reset.
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    /// After an intermediate byte (`ESC ( B`…): the next final ends it.
    EscInter,
    Csi,
    Osc,
    OscEsc,
    /// DCS/SOS/PM/APC payload, until ST.
    Str,
    StrEsc,
}

#[derive(Debug)]
pub struct Scanner {
    state: State,
    /// Body of the current OSC while it can still matter (≤ MAX_SEQUENCE).
    osc: Vec<u8>,
    /// Bytes of the current OSC so far (body only).
    osc_len: usize,
    /// The body is (a prefix of) `7501;…` or `133;…` and within limits.
    osc_keep: bool,
    /// Where the current ESC or OSC began in this buffer, if it began there
    /// in ground state (so it may be removed or held back).
    start: Option<usize>,
    held: Vec<u8>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self {
            state: State::Ground,
            osc: Vec::with_capacity(64),
            osc_len: 0,
            osc_keep: false,
            start: None,
            held: Vec::new(),
        }
    }
}

impl Scanner {
    /// Scans `data` in place: removes complete probes and, when `hold`,
    /// keeps back a trailing possible probe prefix for the next call.
    pub fn feed(&mut self, data: &mut Vec<u8>, hold: bool, events: &mut Vec<Event>) {
        if !self.held.is_empty() {
            let mut joined = std::mem::take(&mut self.held);
            joined.extend_from_slice(data);
            *data = joined;
        }
        self.start = None;
        let mut cut: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        let len = data.len();
        while i < len {
            match self.state {
                State::Ground => match memchr::memchr(ESC, &data[i..]) {
                    None => i = len,
                    Some(at) => {
                        i += at + 1;
                        self.state = State::Esc;
                        self.start = Some(i - 1);
                    }
                },
                State::Esc => {
                    let b = data[i];
                    i += 1;
                    self.state = match b {
                        b']' => {
                            self.osc.clear();
                            self.osc_len = 0;
                            self.osc_keep = true;
                            State::Osc
                        }
                        b'[' => State::Csi,
                        b'P' | b'X' | b'^' | b'_' => State::Str,
                        b'c' => {
                            events.push(Event::Reset);
                            State::Ground
                        }
                        ESC => {
                            // A new sequence starts; it did not start in ground.
                            self.start = None;
                            State::Esc
                        }
                        0x20..=0x2f => State::EscInter,
                        _ => State::Ground,
                    };
                    if !matches!(self.state, State::Osc | State::Esc) {
                        self.start = None;
                    }
                }
                State::EscInter => {
                    let b = data[i];
                    i += 1;
                    match b {
                        0x20..=0x2f => {}
                        ESC => self.state = State::Esc,
                        _ => self.state = State::Ground,
                    }
                }
                State::Csi => {
                    // Parameters and intermediates, then one final byte.
                    while i < len && (0x20..=0x3f).contains(&data[i]) {
                        i += 1;
                    }
                    if i < len {
                        let b = data[i];
                        i += 1;
                        match b {
                            0x40..=0x7e | CAN | SUB => self.state = State::Ground,
                            ESC => self.state = State::Esc,
                            _ => {} // C0 controls execute inside CSI
                        }
                    }
                }
                State::Osc => {
                    let rest = &data[i..];
                    let end = memchr::memchr2(BEL, ESC, rest);
                    let body = &rest[..end.unwrap_or(rest.len())];
                    self.osc_body(body);
                    match end {
                        None => i = len,
                        Some(at) if rest[at] == BEL => {
                            i += at + 1;
                            self.finish_osc(i, &mut cut, events);
                        }
                        Some(at) => {
                            i += at + 1;
                            self.state = State::OscEsc;
                        }
                    }
                }
                State::OscEsc => {
                    if data[i] == b'\\' {
                        i += 1;
                        self.finish_osc(i, &mut cut, events);
                    } else {
                        // ESC aborted the OSC and starts a new sequence.
                        self.start = None;
                        self.state = State::Esc;
                    }
                }
                State::Str => match memchr::memchr(ESC, &data[i..]) {
                    None => i = len,
                    Some(at) => {
                        i += at + 1;
                        self.state = State::StrEsc;
                    }
                },
                State::StrEsc => {
                    if data[i] == b'\\' {
                        i += 1;
                        self.state = State::Ground;
                    } else {
                        self.state = State::Esc;
                    }
                }
            }
        }
        if hold && let Some(s) = self.start.filter(|_| self.maybe_probe()) {
            self.held.extend_from_slice(&data[s..]);
            data.truncate(s);
            self.state = State::Ground;
        }
        if !cut.is_empty() {
            let mut w = cut[0].0;
            for (k, &(_, end)) in cut.iter().enumerate() {
                let next = cut.get(k + 1).map_or(data.len(), |c| c.0);
                data.copy_within(end..next, w);
                w += next - end;
            }
            data.truncate(w);
        }
    }

    /// Releases held-back bytes (timer or EOF), scanned without holding.
    pub fn flush(&mut self, events: &mut Vec<Event>) -> Vec<u8> {
        let mut data = Vec::new();
        self.feed(&mut data, false, events);
        data
    }

    pub fn has_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// The unfinished sequence at the end of the buffer could still become
    /// a probe.
    fn maybe_probe(&self) -> bool {
        match self.state {
            State::Esc => true,
            State::Osc => self.osc_keep && PROBE_BODY.starts_with(&self.osc),
            State::OscEsc => self.osc_keep && self.osc == PROBE_BODY,
            _ => false,
        }
    }

    fn osc_body(&mut self, body: &[u8]) {
        self.osc_len += body.len();
        if !self.osc_keep {
            return;
        }
        // OSC + body + ST must fit the 7501 limit.
        if self.osc_len + 4 > MAX_SEQUENCE {
            self.osc_keep = false;
            return;
        }
        self.osc.extend_from_slice(body);
        let o = &self.osc[..];
        self.osc_keep = [&b"7501;"[..], b"133;"]
            .iter()
            .any(|p| p.starts_with(o) || o.starts_with(p));
    }

    fn finish_osc(&mut self, end: usize, cut: &mut Vec<(usize, usize)>, events: &mut Vec<Event>) {
        self.state = State::Ground;
        let start = self.start.take();
        if !self.osc_keep {
            return;
        }
        let o = &self.osc[..];
        if o == PROBE_BODY {
            events.push(Event::Probe);
            if let Some(s) = start {
                cut.push((s, end));
            }
        } else if let Some(body) = o.strip_prefix(b"7501;") {
            events.push(Event::Report(body.to_vec()));
        } else if let Some(rest) = o.strip_prefix(b"133;A")
            && (rest.is_empty() || rest[0] == b';')
        {
            events.push(Event::Prompt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `chunks` one by one (holding), then flushes.
    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Event>) {
        let mut s = Scanner::default();
        let (mut out, mut ev) = (Vec::new(), Vec::new());
        for c in chunks {
            let mut d = c.to_vec();
            s.feed(&mut d, true, &mut ev);
            out.extend_from_slice(&d);
        }
        out.extend(s.flush(&mut ev));
        (out, ev)
    }

    const CLAUDE_PROBE: &[u8] = b"\x1b[?u\x1b]7501;?\x07\x1b[c";

    #[test]
    fn removes_the_probe_and_keeps_everything_else() {
        let (out, ev) = run(&[b"a\x1b[1mb", CLAUDE_PROBE, b"c"]);
        assert_eq!(out, b"a\x1b[1mb\x1b[?u\x1b[cc");
        assert_eq!(ev, [Event::Probe]);
        let (out, ev) = run(&[b"\x1b]7501;?\x1b\\\x1b]7501;?\x07x"]);
        assert_eq!(out, b"x");
        assert_eq!(ev, [Event::Probe, Event::Probe]);
    }

    #[test]
    fn a_probe_split_at_any_point_is_removed_exactly_once() {
        let stream = [&b"hello "[..], CLAUDE_PROBE, b" world"].concat();
        let want = [&b"hello "[..], b"\x1b[?u\x1b[c", b" world"].concat();
        for a in 0..=stream.len() {
            for b in a..=stream.len() {
                let (out, ev) = run(&[&stream[..a], &stream[a..b], &stream[b..]]);
                assert_eq!(out, want, "split at {a},{b}");
                assert_eq!(ev, [Event::Probe], "split at {a},{b}");
            }
        }
    }

    #[test]
    fn held_bytes_are_at_most_the_probe_prefix() {
        let mut s = Scanner::default();
        let mut ev = Vec::new();
        let mut d = b"text\x1b]7501;".to_vec();
        s.feed(&mut d, true, &mut ev);
        assert_eq!(d, b"text");
        assert!(s.has_held());
        // A different OSC is released at once when it diverges.
        let mut d = b"state=idle\x07".to_vec();
        s.feed(&mut d, true, &mut ev);
        assert_eq!(d, b"\x1b]7501;state=idle\x07");
        assert_eq!(ev, [Event::Report(b"state=idle".to_vec())]);
        // Other unfinished sequences are never held.
        for tail in [&b"\x1b[3"[..], b"\x1b]0;tit", b"\x1bP1$", b"\x1b]75x"] {
            let mut d = tail.to_vec();
            Scanner::default().feed(&mut d, true, &mut ev);
            assert_eq!(d, tail);
        }
    }

    #[test]
    fn flushed_partial_probe_is_answered_but_stays_in_the_stream() {
        let mut s = Scanner::default();
        let mut ev = Vec::new();
        let mut d = b"\x1b]7501;".to_vec();
        s.feed(&mut d, true, &mut ev);
        assert!(d.is_empty());
        assert_eq!(s.flush(&mut ev), b"\x1b]7501;");
        let mut d = b"?\x07".to_vec();
        s.feed(&mut d, true, &mut ev);
        assert_eq!(d, b"?\x07");
        assert_eq!(ev, [Event::Probe]);
    }

    #[test]
    fn probes_inside_other_sequences_are_not_probes() {
        for s in [
            &b"\x1bP7501;?\x1b\\"[..],  // DCS whose payload looks like a probe
            b"\x1b_G]7501;?\x07\x1b\\", // APC payload with BEL
            b"\x1b]7501;?x\x07",        // longer body
            b"\x1b]17501;?\x07",
        ] {
            let (out, ev) = run(&[s]);
            assert_eq!(out, s);
            assert!(!ev.contains(&Event::Probe), "{s:?}");
        }
    }

    #[test]
    fn reports_prompts_and_resets() {
        let input: &[u8] = b"\x1b]7501;state=working:app=x\x1b\\\x1b]133;A\x07\x1b]133;A;cl=m\x07\x1b]133;B\x07\x1b]133;AB\x07\x1bc\x1b(c";
        let (out, ev) = run(&[input]);
        assert_eq!(out, input, "nothing removed");
        assert_eq!(
            ev,
            [
                Event::Report(b"state=working:app=x".to_vec()),
                Event::Prompt,
                Event::Prompt,
                Event::Reset
            ]
        );
    }

    #[test]
    fn oversized_and_aborted_sequences_are_ignored() {
        let big = [
            &b"\x1b]7501;state=idle:msg="[..],
            &vec![b'A'; 5000],
            b"\x07",
        ]
        .concat();
        let (out, ev) = run(&[&big]);
        assert_eq!(out, big);
        assert!(ev.is_empty());
        // ESC aborts an OSC; the new sequence is still seen.
        let (_, ev) = run(&[b"\x1b]7501;state=idle\x1bc"]);
        assert_eq!(ev, [Event::Reset]);
        // CAN in CSI returns to ground.
        let (_, ev) = run(&[b"\x1b[1\x18\x1b]133;A\x07"]);
        assert_eq!(ev, [Event::Prompt]);
    }

    #[test]
    fn a_flood_keeps_memory_bounded() {
        let mut s = Scanner::default();
        let mut ev = Vec::new();
        let mut d = b"\x1b]7501;state=working:msg=".to_vec();
        s.feed(&mut d, true, &mut ev);
        for _ in 0..1000 {
            let mut d = vec![b'A'; 64 * 1024];
            s.feed(&mut d, true, &mut ev);
            assert_eq!(d.len(), 64 * 1024);
        }
        assert!(s.osc.capacity() <= 2 * MAX_SEQUENCE, "{}", s.osc.capacity());
        assert!(ev.is_empty());
    }
}
