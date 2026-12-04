//! Streaming replacement of key values by their placeholders in responses
//! (spec 010 research R7). After each chunk everything is emitted except the
//! longest suffix that is a proper prefix of a value; that suffix waits for
//! the next chunk (usually zero bytes).

use zeroize::Zeroize;

pub struct Scrubber {
    /// (value, placeholder) pairs.
    pairs: Vec<(Vec<u8>, Vec<u8>)>,
    held: Vec<u8>,
}

impl Drop for Scrubber {
    fn drop(&mut self) {
        for (v, _) in &mut self.pairs {
            v.zeroize();
        }
        self.held.zeroize();
    }
}

impl Scrubber {
    pub fn new(pairs: Vec<(Vec<u8>, Vec<u8>)>) -> Scrubber {
        Scrubber {
            pairs: pairs.into_iter().filter(|(v, _)| !v.is_empty()).collect(),
            held: Vec::new(),
        }
    }

    /// Bytes held back for the next chunk.
    pub fn held(&self) -> usize {
        self.held.len()
    }

    /// Scrubs `chunk`; returns what can be sent now.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut buf = std::mem::take(&mut self.held);
        buf.extend_from_slice(chunk);
        let hold = self.hold_len(&buf);
        let (out, used) = self.replace(&buf, buf.len() - hold);
        self.held = buf[used..].to_vec();
        buf.zeroize();
        out
    }

    /// The rest at the end of the body.
    pub fn finish(&mut self) -> Vec<u8> {
        let buf = std::mem::take(&mut self.held);
        let (out, _) = self.replace(&buf, buf.len());
        out
    }

    /// Replaces every value in `bytes` (one shot: header values).
    pub fn all(&self, bytes: &[u8]) -> Vec<u8> {
        self.replace(bytes, bytes.len()).0
    }

    /// Longest suffix of `buf` that is a proper prefix of some value.
    fn hold_len(&self, buf: &[u8]) -> usize {
        let mut best = 0;
        for (v, _) in &self.pairs {
            let max = (v.len() - 1).min(buf.len());
            for n in (best + 1..=max).rev() {
                if buf[buf.len() - n..] == v[..n] {
                    best = n;
                    break;
                }
            }
        }
        best
    }

    /// Replaces matches starting before `end` (a match may run past it);
    /// returns the output and how much of `buf` was consumed.
    fn replace(&self, buf: &[u8], end: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::with_capacity(buf.len());
        let mut i = 0;
        'scan: while i < end {
            for (v, p) in &self.pairs {
                if buf[i..].starts_with(v) {
                    out.extend_from_slice(p);
                    i += v.len();
                    continue 'scan;
                }
            }
            out.push(buf[i]);
            i += 1;
        }
        (out, i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(pairs: &[(&str, &str)]) -> Scrubber {
        Scrubber::new(
            pairs
                .iter()
                .map(|(v, p)| (v.as_bytes().to_vec(), p.as_bytes().to_vec()))
                .collect(),
        )
    }

    fn run(sc: &mut Scrubber, chunks: &[&str]) -> String {
        let mut out = Vec::new();
        for c in chunks {
            out.extend(sc.push(c.as_bytes()));
        }
        out.extend(sc.finish());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn split_values_are_replaced() {
        let mut sc = s(&[("SECRETVALUE", "PLACEHOLDR")]);
        assert_eq!(run(&mut sc, &["a SECRE", "TVALUE b"]), "a PLACEHOLDR b");
        let mut sc = s(&[("SECRETVALUE", "P")]);
        assert_eq!(run(&mut sc, &["xSEC", "RETVA", "LUEy"]), "xPy");
    }

    #[test]
    fn several_values_end_of_body_and_false_starts() {
        let mut sc = s(&[("AAAB", "<1>"), ("XYZ", "<2>")]);
        assert_eq!(run(&mut sc, &["AAAAB XY", "Z AA"]), "A<1> <2> AA");
        let mut sc = s(&[("tail", "T")]);
        assert_eq!(run(&mut sc, &["the end is tail"]), "the end is T");
    }

    #[test]
    fn hold_back_is_zero_without_a_prefix_suffix() {
        let mut sc = s(&[("sk-secret", "sk-place")]);
        let out = sc.push(b"no key here");
        assert_eq!(out, b"no key here");
        assert_eq!(sc.held(), 0);
        let out = sc.push(b"almost sk-se");
        assert_eq!(out, b"almost ");
        assert_eq!(sc.held(), 5);
        assert_eq!(sc.finish(), b"sk-se");
    }

    #[test]
    fn header_values() {
        let sc = s(&[("sk-real", "sk-fake")]);
        assert_eq!(
            sc.all(b"Bearer sk-real, sk-real"),
            b"Bearer sk-fake, sk-fake"
        );
    }
}
