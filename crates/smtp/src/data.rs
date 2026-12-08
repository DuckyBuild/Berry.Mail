use rmail_net::Transport;
use std::io::{self, BufRead, BufReader, Read, Write};

/// Cap allocation before searching for the delimiter, including on partial TCP reads.
pub(crate) fn line(input: &mut impl BufRead, buffer: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    buffer.clear();
    let count = input.take(limit as u64 + 1).read_until(b'\n', buffer)?;
    // read_until also returns a partial line when the peer closes the stream.
    if count <= limit && !buffer.ends_with(b"\n") {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if count > limit || !buffer.ends_with(b"\r\n") || buffer[..count - 2].contains(&b'\r') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid SMTP line",
        ));
    }
    Ok(())
}

/// A truncated control line cannot be followed safely by another command.
pub(crate) fn control_line(
    input: &mut BufReader<Box<dyn Transport>>,
    buffer: &mut Vec<u8>,
    too_long: &[u8],
) -> io::Result<()> {
    const WIRE_LIMIT: usize = 12288;
    let result = line(input, buffer, WIRE_LIMIT);
    if buffer.len() > WIRE_LIMIT {
        input.get_mut().write_all(too_long)?;
        input.get_mut().finish()?;
    }
    result
}

const MAX_RECEIVED_HEADERS: u8 = 100;

/// EOF is exposed to storage only after the SMTP end-of-data delimiter.
pub(crate) struct Data<'a, R> {
    input: &'a mut R,
    buffer: Vec<u8>,
    offset: usize,
    pub complete: bool,
    pub failure: Option<io::ErrorKind>,
    remaining: u64,
    in_headers: bool,
    received_headers: u8,
}
impl<'a, R: BufRead> Data<'a, R> {
    pub fn too_many_hops(&self) -> bool {
        self.received_headers > MAX_RECEIVED_HEADERS
    }

    /// After a size rejection the offending line was consumed in full. Allow a
    /// bounded tail through the terminator before accepting another transaction.
    pub fn finish_oversized(&mut self) {
        if self.failure != Some(io::ErrorKind::FileTooLarge) {
            return;
        }
        let mut tail = (&mut *self.input).take(64 * 1024);
        while line(&mut tail, &mut self.buffer, 1001).is_ok() {
            if self.buffer == b".\r\n" {
                self.complete = true;
                break;
            }
        }
    }

    pub fn new(input: &'a mut R, limit: u64) -> Self {
        Self {
            input,
            buffer: Vec::new(),
            offset: 0,
            complete: false,
            failure: None,
            remaining: limit,
            in_headers: true,
            received_headers: 0,
        }
    }
}
impl<R: BufRead> Read for Data<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.complete || out.is_empty() {
            return Ok(0);
        }
        while self.offset == self.buffer.len() {
            line(self.input, &mut self.buffer, 1001)
                .inspect_err(|e| self.failure = Some(e.kind()))?;
            if self.buffer == b".\r\n" {
                self.complete = true;
                // Finish DATA before rejecting so the next command stays synchronized.
                if self.too_many_hops() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Too many mail hops",
                    ));
                }
                return Ok(0);
            }
            self.offset = usize::from(self.buffer.starts_with(b"."));
            let bytes = (self.buffer.len() - self.offset) as u64;
            if bytes > 1000 {
                self.failure = Some(io::ErrorKind::InvalidData);
                return Err(io::ErrorKind::InvalidData.into());
            }
            if bytes > self.remaining {
                self.failure = Some(io::ErrorKind::FileTooLarge);
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            self.remaining -= bytes;
            if self.in_headers {
                let line = &self.buffer[self.offset..];
                if line == b"\r\n" {
                    self.in_headers = false;
                } else if line
                    .get(..9)
                    .is_some_and(|name| name.eq_ignore_ascii_case(b"Received:"))
                {
                    self.received_headers = self.received_headers.saturating_add(1);
                }
            }
            if self.too_many_hops() {
                self.offset = self.buffer.len();
            }
        }
        let n = (&self.buffer[self.offset..]).read(out)?;
        self.offset += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_counts_unstuffed_octets_and_preserves_the_next_command() {
        let mut wire = &b"..hi\r\n.\r\nNOOP\r\n"[..];
        let mut data = Data::new(&mut wire, 5);
        let mut raw = Vec::new();
        data.read_to_end(&mut raw).unwrap();
        assert_eq!(raw, b".hi\r\n");
        assert!(data.complete);
        assert_eq!(wire, b"NOOP\r\n");
    }

    #[test]
    fn looped_data_stops_spooling_but_still_counts_discarded_octets() {
        let accepted = "Received: from upstream.example\r\n".repeat(100);
        let excess = "Received: from loop.example\r\n\r\n";
        let wire = format!("{accepted}{excess}body\r\n.\r\nNOOP\r\n");
        for (limit, error, complete) in [
            (wire.len(), io::ErrorKind::InvalidData, true),
            (
                accepted.len() + excess.len(),
                io::ErrorKind::FileTooLarge,
                false,
            ),
        ] {
            let mut input = wire.as_bytes();
            let mut data = Data::new(&mut input, limit as u64);
            let mut staged = Vec::new();
            assert_eq!(data.read_to_end(&mut staged).unwrap_err().kind(), error);
            assert_eq!(staged, accepted.as_bytes());
            assert_eq!(data.complete, complete);
            if complete {
                assert_eq!(input, b"NOOP\r\n");
            }
        }
    }

    #[test]
    fn oversized_data_drain_requires_a_framed_terminator_within_the_budget() {
        for (tail, finishes) in [
            ("..\r\nNOOP\r\n.\r\n".into(), true),
            ("..\r\n".into(), false),
            ("invalid\n.\r\n".into(), false),
            ("a\r\n".repeat(22_000) + ".\r\n", false),
        ] {
            let wire = format!("long\r\n{tail}QUIT\r\n");
            let mut input = wire.as_bytes();
            let mut data = Data::new(&mut input, 1);
            let mut staged = Vec::new();
            assert_eq!(
                data.read_to_end(&mut staged).unwrap_err().kind(),
                io::ErrorKind::FileTooLarge
            );
            data.finish_oversized();
            assert_eq!(data.complete, finishes);
            assert!(staged.is_empty());
            if finishes {
                assert_eq!(input, b"QUIT\r\n");
            }
        }
    }

    #[test]
    fn malformed_truncated_or_oversized_stream_never_finishes() {
        for (wire, reason) in [
            (&b"abcd\r\n.\r\n"[..], io::ErrorKind::FileTooLarge),
            (&b"a\n.\r\n"[..], io::ErrorKind::InvalidData),
            (&b"a\r\n"[..], io::ErrorKind::UnexpectedEof),
            (&b"abc"[..], io::ErrorKind::UnexpectedEof),
            (&b"abc\r"[..], io::ErrorKind::UnexpectedEof),
        ] {
            let mut input = wire;
            let mut data = Data::new(&mut input, 5);
            assert_eq!(
                data.read_to_end(&mut Vec::new()).unwrap_err().kind(),
                reason
            );
            assert!(!data.complete);
        }
    }
}
