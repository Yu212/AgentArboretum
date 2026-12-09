//! Shared parser helpers used by both `codex.rs` and `claude.rs` (and the
//! on-demand transcript reader). The two providers do very different things
//! with the parsed JSONL, but the tape-reading and string-trimming primitives
//! are identical.
use anyhow::{Context, Result};
use chrono::DateTime;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub const SEARCHABLE_CAP: usize = 16 * 1024;
pub const USER_PROMPT_CAP: usize = 4 * 1024;
pub const TITLE_LEN: usize = 200;
/// Hard cap on a single JSONL line. Lines beyond this are almost always
/// malformed (interrupted writes); we skip them rather than letting the
/// read buffer balloon to gigabytes.
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;

/// Open `path`, seek to `start_offset`, and stream every newline-delimited
/// line through `on_line(line_start, line_end, slice)`. The slice excludes the
/// trailing `\n` and is only valid for the duration of the callback.
///
/// Lines longer than [`MAX_LINE_BYTES`] are skipped with a `tracing::warn` and
/// the callback is not invoked for them; the offset still advances past them.
/// Returns the byte offset reached at EOF.
pub fn stream_jsonl_lines<F>(path: &Path, start_offset: u64, mut on_line: F) -> Result<u64>
where
    F: FnMut(u64, u64, &[u8]),
{
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    if start_offset > 0 {
        f.seek(SeekFrom::Start(start_offset))?;
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut offset = start_offset;
    let mut buf: Vec<u8> = Vec::with_capacity(8 * 1024);
    loop {
        buf.clear();
        let (n, truncated) = read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES)?;
        if n == 0 {
            break;
        }
        let line_start = offset;
        let line_end = offset + n as u64;
        offset = line_end;
        if truncated {
            tracing::warn!(
                file = %path.display(),
                offset = line_start,
                len = n,
                "skipped oversized JSONL line",
            );
            continue;
        }
        let slice = if buf.last() == Some(&b'\n') {
            &buf[..buf.len() - 1]
        } else {
            &buf[..]
        };
        if slice.is_empty() {
            continue;
        }
        on_line(line_start, line_end, slice);
    }
    Ok(offset)
}

/// Like `BufRead::read_until`, but bounded: lines longer than `max` are
/// consumed up to the next newline (or EOF) and reported via the `truncated`
/// flag. Returns `(bytes_consumed_from_stream, truncated)`.
fn read_line_capped<R: BufRead>(
    r: &mut R,
    out: &mut Vec<u8>,
    max: usize,
) -> io::Result<(usize, bool)> {
    let mut consumed = 0usize;
    let mut truncated = false;
    loop {
        let avail = r.fill_buf()?;
        if avail.is_empty() {
            break;
        }
        let nl = avail.iter().position(|&b| b == b'\n');
        let take = nl.map(|i| i + 1).unwrap_or(avail.len());
        if !truncated && out.len() + take <= max {
            out.extend_from_slice(&avail[..take]);
        } else {
            truncated = true;
            out.clear();
        }
        r.consume(take);
        consumed += take;
        if nl.is_some() {
            break;
        }
    }
    Ok((consumed, truncated))
}

/// Open `path`, seek to `byte_start`, and read up to `byte_end - byte_start`
/// bytes into a fresh buffer. The read is best-effort: if the file is shorter
/// than `byte_end`, the buffer is truncated to what was actually read.
pub fn read_byte_range(path: &Path, byte_start: u64, byte_end: u64) -> Result<Vec<u8>> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    f.seek(SeekFrom::Start(byte_start))?;
    let len = byte_end.saturating_sub(byte_start) as usize;
    let mut buf = vec![0u8; len];
    let read = f.read(&mut buf)?;
    buf.truncate(read);
    Ok(buf)
}

/// Parse an RFC3339 timestamp to milliseconds-since-epoch; 0 on miss.
pub fn ts_ms(s: Option<&str>) -> i64 {
    s.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

/// Truncate `s` to at most `max` bytes on a char boundary, appending `…` when
/// it actually shortens.
pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut idx = max;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    let mut out = s[..idx].to_string();
    out.push('…');
    out
}

/// Append `src` to `dst` with a newline separator, but stop once `cap` bytes
/// have been written (truncating the tail of `src` with `…` if needed).
pub fn append_capped(dst: &mut String, src: &str, cap: usize) {
    if dst.len() >= cap {
        return;
    }
    if !dst.is_empty() {
        dst.push('\n');
    }
    let remaining = cap.saturating_sub(dst.len());
    if src.len() <= remaining {
        dst.push_str(src);
    } else {
        let mut idx = remaining;
        while idx > 0 && !src.is_char_boundary(idx) {
            idx -= 1;
        }
        dst.push_str(&src[..idx]);
        dst.push('…');
    }
}

/// Codex serializes some application-generated context as `role=user` even
/// though it is not a message authored by the user. Newer rollouts no longer
/// emit the parallel `event_msg.user_message`, so callers that consume
/// `response_item.message` must explicitly exclude these wrappers.
pub(crate) fn is_synthetic_user_context(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("<environment_context>")
        || text.starts_with("# AGENTS.md instructions")
        || text.starts_with("<codex_internal_context")
}

#[cfg(test)]
mod tests {
    use super::is_synthetic_user_context;

    #[test]
    fn distinguishes_user_prompts_from_generated_context() {
        assert!(is_synthetic_user_context(
            "<environment_context>...</environment_context>"
        ));
        assert!(is_synthetic_user_context(
            "# AGENTS.md instructions\n<INSTRUCTIONS>"
        ));
        assert!(is_synthetic_user_context(
            "<codex_internal_context source=\"goal\">continue"
        ));
        assert!(!is_synthetic_user_context("continue"));
        assert!(!is_synthetic_user_context(
            "Please inspect <environment_context>"
        ));
    }
}
