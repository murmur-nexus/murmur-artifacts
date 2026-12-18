//! A GitHub Actions job log, made readable and small: [`TailBuffer`] holds the end of a log of
//! any length while counting all of it, [`strip_terminal_codes`] removes what a terminal would
//! have drawn rather than shown, and [`cut_log`] keeps the last lines that fit a tool result.

/// The lines `job_log` keeps when the call names no `tail_lines`.
pub const DEFAULT_LOG_TAIL_LINES: usize = 500;
/// The most lines `job_log` keeps, whatever the call asks for.
pub const MAX_LOG_TAIL_LINES: usize = 5000;
/// The most bytes `job_log`'s `log` holds, its marker line included.
pub const MAX_LOG_RESULT_BYTES: usize = 65536;
/// The most bytes of a downloaded log held in memory: the end of the log, however long it is.
pub const LOG_DOWNLOAD_WINDOW_BYTES: usize = 1024 * 1024;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const BOM: &[u8] = b"\xef\xbb\xbf";

/// The last `keep_last` bytes of a stream pushed in chunks of any size, with the length and
/// newline count of the whole stream.
#[derive(Debug)]
pub struct TailBuffer {
    keep_last: usize,
    held: Vec<u8>,
    bytes_total: u64,
    newlines_total: u64,
}

impl TailBuffer {
    pub fn new(keep_last: usize) -> Self {
        Self {
            keep_last,
            held: Vec::new(),
            bytes_total: 0,
            newlines_total: 0,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        self.bytes_total += chunk.len() as u64;
        self.newlines_total += chunk.iter().filter(|&&b| b == b'\n').count() as u64;
        if chunk.len() >= self.keep_last {
            self.held.clear();
            self.held
                .extend_from_slice(&chunk[chunk.len() - self.keep_last..]);
            return;
        }
        self.held.extend_from_slice(chunk);
        // Dropping the front only once twice the window is held keeps each push amortised
        // linear in its own length.
        if self.held.len() > self.keep_last.saturating_mul(2) {
            let excess = self.held.len() - self.keep_last;
            self.held.drain(..excess);
        }
    }

    /// `(tail, bytes_total, newlines_total)`: at most the last `keep_last` bytes, and the
    /// whole stream's length and number of `\n` bytes.
    pub fn finish(mut self) -> (Vec<u8>, u64, u64) {
        if self.held.len() > self.keep_last {
            let excess = self.held.len() - self.keep_last;
            self.held.drain(..excess);
        }
        (self.held, self.bytes_total, self.newlines_total)
    }
}

/// The lines in a stream of `bytes_total` bytes holding `newlines_total` newlines whose last
/// byte is `last_byte`: one per `\n`, plus one for a last line with no `\n` after it.
pub fn count_lines(bytes_total: u64, newlines_total: u64, last_byte: Option<u8>) -> u64 {
    if bytes_total == 0 || last_byte == Some(b'\n') {
        newlines_total
    } else {
        newlines_total + 1
    }
}

/// `bytes` without a leading UTF-8 BOM and without terminal escape sequences:
///
/// - CSI: `ESC [`, parameter bytes 0x30–0x3F, intermediate bytes 0x20–0x2F, one final byte
///   0x40–0x7E. One cut short by any other byte loses what it had read so far, and that byte
///   is kept.
/// - OSC: `ESC ]` up to and including BEL or `ESC \`. One with neither before the end of its
///   line ends there, and the `\n` is kept.
/// - Any other `ESC` followed by a byte 0x30–0x7E: both bytes; with intermediate bytes
///   0x20–0x2F between them (such as `ESC ( B`), those too.
/// - A lone `ESC`.
///
/// No `\n` is ever removed, so the stripped text has as many lines as `bytes`.
pub fn strip_terminal_codes(bytes: &[u8]) -> Vec<u8> {
    let bytes = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != ESC {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        match bytes.get(i + 1) {
            Some(b'[') => {
                i += 2;
                while matches!(bytes.get(i), Some(0x30..=0x3f)) {
                    i += 1;
                }
                while matches!(bytes.get(i), Some(0x20..=0x2f)) {
                    i += 1;
                }
                if matches!(bytes.get(i), Some(0x40..=0x7e)) {
                    i += 1;
                }
            }
            Some(b']') => {
                i += 2;
                loop {
                    match bytes.get(i) {
                        None | Some(b'\n') => break,
                        Some(&BEL) => {
                            i += 1;
                            break;
                        }
                        Some(&ESC) if bytes.get(i + 1) == Some(&b'\\') => {
                            i += 2;
                            break;
                        }
                        Some(_) => i += 1,
                    }
                }
            }
            Some(0x20..=0x7e) => {
                // An nF sequence's intermediate bytes 0x20–0x2F come before its final byte.
                i += 1;
                while matches!(bytes.get(i), Some(0x20..=0x2f)) {
                    i += 1;
                }
                if matches!(bytes.get(i), Some(0x30..=0x7e)) {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// `bytes` as text: invalid UTF-8 becomes U+FFFD, and a `\r` directly before a `\n` is dropped.
pub fn decode_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// A log ready to return.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CutLog {
    /// The kept lines joined by `\n`, after a marker line when anything was cut.
    pub text: String,
    pub truncated: bool,
    /// The lines of the whole log.
    pub lines_total: u64,
    /// The log lines in `text`, the marker not counted.
    pub lines_returned: u64,
}

/// The log a stream ends in, given its held `tail` and the whole stream's counts: stripped,
/// decoded, and cut to its last `tail_lines` lines and to [`MAX_LOG_RESULT_BYTES`].
///
/// When `tail` holds less than the whole stream, its first line is a fragment of a longer
/// one; it is dropped unless it is the only line held, in which case it reads as cut.
pub fn cut_log(tail: &[u8], bytes_total: u64, newlines_total: u64, tail_lines: usize) -> CutLog {
    let lines_total = count_lines(bytes_total, newlines_total, tail.last().copied());
    let windowed = (tail.len() as u64) < bytes_total;
    let text = decode_lossy(&strip_terminal_codes(tail));
    let mut lines: Vec<&str> = match text.strip_suffix('\n') {
        _ if text.is_empty() => Vec::new(),
        Some(body) => body.split('\n').collect(),
        None => text.split('\n').collect(),
    };
    if windowed && lines.len() > 1 {
        lines.remove(0);
    }
    let fragment = windowed && lines.len() == 1;
    let mut kept = &lines[lines.len().saturating_sub(tail_lines)..];

    while !kept.is_empty() {
        let returned = kept.len() as u64;
        let truncated = fragment || returned < lines_total;
        let marker = truncated.then(|| marker(lines_total, returned, None));
        let text = render(marker.as_deref(), kept);
        if text.len() <= MAX_LOG_RESULT_BYTES {
            return CutLog {
                text,
                truncated,
                lines_total,
                lines_returned: returned,
            };
        }
        if kept.len() == 1 {
            return cut_one_line(kept[0], lines_total);
        }
        kept = &kept[1..];
    }
    CutLog {
        text: if lines_total > 0 {
            marker(lines_total, 0, None)
        } else {
            String::new()
        },
        truncated: lines_total > 0,
        lines_total,
        lines_returned: 0,
    }
}

/// The end of `line`, alone over the cap, after a marker saying so: as many bytes as fit, cut
/// on a character boundary.
fn cut_one_line(line: &str, lines_total: u64) -> CutLog {
    let mut keep = MAX_LOG_RESULT_BYTES;
    loop {
        let mut start = line.len() - keep.min(line.len());
        while !line.is_char_boundary(start) {
            start += 1;
        }
        let end = &line[start..];
        let text = render(Some(&marker(lines_total, 1, Some(end.len()))), &[end]);
        if text.len() <= MAX_LOG_RESULT_BYTES {
            return CutLog {
                text,
                truncated: true,
                lines_total,
                lines_returned: 1,
            };
        }
        keep = keep.saturating_sub(text.len() - MAX_LOG_RESULT_BYTES);
    }
}

/// `marker` as the first line, if any, then `kept` joined by `\n`.
fn render(marker: Option<&str>, kept: &[&str]) -> String {
    let mut out = String::new();
    if let Some(marker) = marker {
        out.push_str(marker);
        if !kept.is_empty() {
            out.push('\n');
        }
    }
    out.push_str(&kept.join("\n"));
    out
}

/// The first line of a cut log.
fn marker(lines_total: u64, returned: u64, first_bytes: Option<usize>) -> String {
    let cut = lines_total.saturating_sub(returned);
    let mut text = format!(
        "[tool-github: {cut} lines cut, showing the last {returned} of {lines_total} lines"
    );
    if let Some(bytes) = first_bytes {
        text.push_str(&format!(
            "; the first line shown is cut to its last {bytes} bytes"
        ));
    }
    text.push(']');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| {
                if i % 97 == 0 {
                    b'\n'
                } else {
                    b'a' + (i % 26) as u8
                }
            })
            .collect()
    }

    #[test]
    fn a_three_mib_stream_keeps_its_last_mib_and_counts_all_of_it() {
        let data = stream(3 * 1024 * 1024 + 5);
        let newlines = data.iter().filter(|&&b| b == b'\n').count() as u64;
        for chunk in [1usize, 7, 16384] {
            let mut buffer = TailBuffer::new(LOG_DOWNLOAD_WINDOW_BYTES);
            for piece in data.chunks(chunk) {
                buffer.push(piece);
            }
            let (tail, bytes_total, newlines_total) = buffer.finish();
            assert_eq!(bytes_total, data.len() as u64, "chunk {chunk}");
            assert_eq!(newlines_total, newlines, "chunk {chunk}");
            assert_eq!(
                tail,
                data[data.len() - LOG_DOWNLOAD_WINDOW_BYTES..],
                "chunk {chunk}"
            );
        }
    }

    #[test]
    fn newlines_on_chunk_boundaries_are_each_counted_once() {
        let data = b"\n\nab\n\n\ncd\n".repeat(1000);
        for chunk in [1usize, 2, 3, 5] {
            let mut buffer = TailBuffer::new(16);
            for piece in data.chunks(chunk) {
                buffer.push(piece);
            }
            let (tail, bytes_total, newlines_total) = buffer.finish();
            assert_eq!(bytes_total, data.len() as u64);
            assert_eq!(newlines_total, 6000);
            assert_eq!(tail, data[data.len() - 16..]);
        }
    }

    #[test]
    fn a_short_stream_is_kept_whole() {
        let mut buffer = TailBuffer::new(LOG_DOWNLOAD_WINDOW_BYTES);
        buffer.push(b"one\n");
        buffer.push(b"two");
        assert_eq!(buffer.finish(), (b"one\ntwo".to_vec(), 7, 1));
        assert_eq!(TailBuffer::new(8).finish(), (Vec::new(), 0, 0));
    }

    #[test]
    fn lines_count_a_last_line_without_a_newline() {
        assert_eq!(count_lines(0, 0, None), 0);
        assert_eq!(count_lines(4, 1, Some(b'\n')), 1);
        assert_eq!(count_lines(7, 1, Some(b'o')), 2);
    }

    #[test]
    fn colour_and_title_codes_are_stripped() {
        let raw =
            b"\xef\xbb\xbf\x1b[31merror\x1b[0m: boom\r\n\x1b]0;title\x07next\x1b[1;2;3mline\r\n";
        assert_eq!(
            decode_lossy(&strip_terminal_codes(raw)),
            "error: boom\nnextline\n"
        );
    }

    #[test]
    fn every_escape_form_is_removed_and_no_newline_is() {
        let cases: [(&[u8], &str); 8] = [
            (b"a\x1b]8;;http://x\x1b\\b", "ab"),
            (b"a\x1b(Bb", "ab"),
            (b"a\x1b7b\x1b8", "ab"),
            (b"a\x1b", "a"),
            (b"a\x1b\nb", "a\nb"),
            (b"a\x1b]unterminated\nb", "a\nb"),
            (b"a\x1b[12\nb", "a\nb"),
            (b"a\x1b[?25lb", "ab"),
        ];
        for (raw, expected) in cases {
            assert_eq!(
                decode_lossy(&strip_terminal_codes(raw)),
                expected,
                "{raw:?}"
            );
        }
    }

    #[test]
    fn invalid_utf8_reads_as_the_replacement_character() {
        assert_eq!(decode_lossy(b"a\xffb\r\nc\r"), "a\u{fffd}b\nc\r");
    }

    fn numbered(count: usize) -> Vec<u8> {
        (1..=count)
            .map(|n| format!("line {n}\n"))
            .collect::<String>()
            .into_bytes()
    }

    #[test]
    fn a_short_log_is_returned_whole_without_a_marker() {
        let log = numbered(3);
        let cut = cut_log(&log, log.len() as u64, 3, DEFAULT_LOG_TAIL_LINES);
        assert_eq!(cut.text, "line 1\nline 2\nline 3");
        assert!(!cut.truncated);
        assert_eq!((cut.lines_total, cut.lines_returned), (3, 3));
    }

    #[test]
    fn a_long_log_keeps_its_last_lines_after_a_marker() {
        let log = numbered(2000);
        let cut = cut_log(&log, log.len() as u64, 2000, DEFAULT_LOG_TAIL_LINES);
        let lines: Vec<&str> = cut.text.lines().collect();
        assert_eq!(
            lines[0],
            "[tool-github: 1500 lines cut, showing the last 500 of 2000 lines]"
        );
        assert_eq!(lines[1], "line 1501");
        assert_eq!(lines[500], "line 2000");
        assert_eq!(lines.len(), 501);
        assert!(cut.truncated);
    }

    #[test]
    fn the_byte_cap_drops_whole_lines_from_the_front() {
        let log: Vec<u8> = (1..=600)
            .map(|n| format!("{n:0>199}\n"))
            .collect::<String>()
            .into_bytes();
        let cut = cut_log(&log, log.len() as u64, 600, 600);
        assert!(cut.text.len() <= MAX_LOG_RESULT_BYTES, "{}", cut.text.len());
        let lines: Vec<&str> = cut.text.lines().collect();
        assert!(lines[0].starts_with("[tool-github: "), "{}", lines[0]);
        assert_eq!(lines.last().unwrap(), &format!("{:0>199}", 600));
        let first: usize = lines[1].parse().unwrap();
        assert_eq!(cut.lines_returned as usize, 600 - first + 1);
        // One line more would not have fitted.
        assert!(cut.text.len() + 200 > MAX_LOG_RESULT_BYTES);
    }

    #[test]
    fn one_line_over_the_cap_keeps_its_end_on_a_character_boundary() {
        let line = "é".repeat(50_000);
        let cut = cut_log(line.as_bytes(), line.len() as u64, 0, 500);
        assert!(cut.text.len() <= MAX_LOG_RESULT_BYTES);
        let (marker, kept) = cut.text.split_once('\n').unwrap();
        assert!(marker.contains("the first line shown is cut"), "{marker}");
        assert!(line.ends_with(kept));
        assert!(kept.chars().all(|c| c == 'é'));
        assert!(cut.text.len() > MAX_LOG_RESULT_BYTES - 2);
        assert_eq!((cut.lines_total, cut.lines_returned), (1, 1));
        assert!(cut.truncated);
    }

    #[test]
    fn a_windowed_tail_drops_its_partial_first_line() {
        let log = numbered(10);
        let tail = &log[3..];
        let cut = cut_log(tail, log.len() as u64, 10, 500);
        assert_eq!(cut.lines_total, 10);
        assert_eq!(cut.lines_returned, 9);
        assert!(cut.truncated);
        assert!(cut
            .text
            .ends_with("line 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\nline 10"));
        assert!(
            cut.text.starts_with("[tool-github: 1 lines cut"),
            "{}",
            cut.text
        );
    }

    #[test]
    fn an_empty_log_is_empty() {
        let cut = cut_log(b"", 0, 0, 500);
        assert_eq!(cut.text, "");
        assert!(!cut.truncated);
        assert_eq!((cut.lines_total, cut.lines_returned), (0, 0));
    }
}
