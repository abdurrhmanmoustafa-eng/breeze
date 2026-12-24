//! Server-sent events: bytes in, the `data` of each event out.

#[derive(Default)]
pub struct Events {
    buf: Vec<u8>,
    data: String,
}

impl Events {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(bytes);
        let mut out = vec![];
        while let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            self.line(line.trim_end_matches(['\n', '\r']), &mut out);
        }
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<String>) {
        if line.is_empty() {
            if !self.data.is_empty() {
                out.push(std::mem::take(&mut self.data));
            }
        } else if let Some(d) = line.strip_prefix("data:") {
            if !self.data.is_empty() {
                self.data.push('\n');
            }
            self.data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
    }

    /// The last event of a stream that ended without a blank line.
    pub fn finish(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.buf);
        let mut out = vec![];
        self.line(String::from_utf8_lossy(&rest).trim_end_matches('\r'), &mut out);
        self.line("", &mut out);
        out.pop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_any_split() {
        let text = "event: a\ndata: {\"x\":\"é\"}\n\n: ping\n\ndata: one\ndata: two\r\n\r\ndata: last".as_bytes();
        for cut in 0..text.len() {
            let mut e = Events::default();
            let mut got = e.feed(&text[..cut]);
            got.extend(e.feed(&text[cut..]));
            got.extend(e.finish());
            assert_eq!(got, ["{\"x\":\"é\"}", "one\ntwo", "last"], "cut at {cut}");
        }
    }
}
