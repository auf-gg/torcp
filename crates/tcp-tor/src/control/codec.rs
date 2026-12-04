//! Tor control-spec framing, replacing `TControlThread.GetData`'s line splitting.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

pub const MAX_LINE: usize = 65_536;
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;

#[derive(thiserror::Error, Debug)]
pub enum CodecError {
    #[error("control I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("control read timed out")]
    Timeout,
    #[error("control connection ended")]
    Eof,
    #[error("control message exceeds size limit")]
    TooLarge,
    #[error("malformed control message: {0}")]
    Malformed(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyLine {
    pub text: String,
    pub data: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub lines: Vec<ReplyLine>,
}

pub struct ControlCodec<R> {
    reader: BufReader<R>,
    timeout: Duration,
    response: Vec<ReplyLine>,
    event: Vec<ReplyLine>,
    buffered: usize,
    line_buffer: Vec<u8>,
    data_line: Option<(u16, ReplyLine)>,
}

impl<R: AsyncRead + Unpin> ControlCodec<R> {
    pub fn new(reader: R, timeout: Duration) -> Self {
        Self {
            reader: BufReader::new(reader),
            timeout,
            response: Vec::new(),
            event: Vec::new(),
            buffered: 0,
            line_buffer: Vec::new(),
            data_line: None,
        }
    }

    pub async fn read_message(&mut self) -> Result<Reply, CodecError> {
        loop {
            let line = self.read_line().await?;
            if let Some((code, mut data_line)) = self.data_line.take() {
                if line == "." {
                    let target = if code == 650 {
                        &mut self.event
                    } else {
                        &mut self.response
                    };
                    target.push(data_line);
                } else {
                    let line = if line.starts_with("..") {
                        &line[1..]
                    } else {
                        &line
                    };
                    self.buffered = self
                        .buffered
                        .checked_add(line.len() + 1)
                        .ok_or(CodecError::TooLarge)?;
                    if self.buffered > MAX_MESSAGE {
                        return Err(CodecError::TooLarge);
                    }
                    if let Some(data) = &mut data_line.data {
                        data.push_str(line);
                        data.push('\n');
                    }
                    self.data_line = Some((code, data_line));
                }
                continue;
            }
            let bytes = line.as_bytes();
            if bytes.len() < 4
                || !bytes[..3].iter().all(u8::is_ascii_digit)
                || !matches!(bytes[3], b' ' | b'-' | b'+')
            {
                return Err(CodecError::Malformed("status line"));
            }
            let code = line[..3]
                .parse::<u16>()
                .map_err(|_| CodecError::Malformed("status code"))?;
            let text = line[4..].to_owned();
            self.buffered = self
                .buffered
                .checked_add(text.len() + 4)
                .ok_or(CodecError::TooLarge)?;
            if self.buffered > MAX_MESSAGE {
                return Err(CodecError::TooLarge);
            }
            if bytes[3] == b'+' {
                self.data_line = Some((
                    code,
                    ReplyLine {
                        text,
                        data: Some(String::new()),
                    },
                ));
                continue;
            }
            let target = if code == 650 {
                &mut self.event
            } else {
                &mut self.response
            };
            target.push(ReplyLine { text, data: None });
            if bytes[3] == b' ' {
                let lines = std::mem::take(target);
                self.buffered = self
                    .response
                    .iter()
                    .chain(&self.event)
                    .map(|line| line.text.len() + 4 + line.data.as_ref().map_or(0, String::len))
                    .sum();
                return Ok(Reply { code, lines });
            }
        }
    }

    async fn read_line(&mut self) -> Result<String, CodecError> {
        tokio::time::timeout(self.timeout, async {
            loop {
                let buffer = self.reader.fill_buf().await?;
                if buffer.is_empty() {
                    return Err(CodecError::Eof);
                }
                let count = buffer
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(buffer.len(), |n| n + 1);
                if self.line_buffer.len() + count > MAX_LINE {
                    return Err(CodecError::TooLarge);
                }
                self.line_buffer.extend_from_slice(&buffer[..count]);
                self.reader.consume(count);
                if self.line_buffer.last() == Some(&b'\n') {
                    break;
                }
            }
            let mut line = std::mem::take(&mut self.line_buffer);
            if !line.ends_with(b"\r\n") {
                return Err(CodecError::Malformed("missing CRLF"));
            }
            line.truncate(line.len() - 2);
            String::from_utf8(line).map_err(|_| CodecError::Malformed("non-UTF-8 text"))
        })
        .await
        .map_err(|_| CodecError::Timeout)?
    }
}

impl<R: AsyncRead + AsyncWrite + Unpin> ControlCodec<R> {
    pub async fn write_command(&mut self, command: &str) -> Result<(), CodecError> {
        tokio::time::timeout(self.timeout, async {
            let writer = self.reader.get_mut();
            writer.write_all(command.as_bytes()).await?;
            writer.write_all(b"\r\n").await?;
            writer.flush().await?;
            Ok::<(), CodecError>(())
        })
        .await
        .map_err(|_| CodecError::Timeout)?
    }
}

/// Control-spec quoted strings, including C-style and three-digit octal escapes.
pub fn words(input: &str) -> Result<Vec<String>, CodecError> {
    let mut result = Vec::new();
    let mut word = Vec::new();
    let mut quoted = false;
    let mut present = false;
    let mut chars = input.bytes().peekable();
    while let Some(byte) = chars.next() {
        match byte {
            b'"' => {
                quoted = !quoted;
                present = true;
            }
            b'\\' if quoted => {
                let escaped = chars
                    .next()
                    .ok_or(CodecError::Malformed("trailing escape"))?;
                word.push(match escaped {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'"' | b'\\' => escaped,
                    b'0'..=b'7' => {
                        let mut value = u16::from(escaped - b'0');
                        for _ in 0..2 {
                            let next = chars
                                .next()
                                .ok_or(CodecError::Malformed("short octal escape"))?;
                            if !(b'0'..=b'7').contains(&next) {
                                return Err(CodecError::Malformed("invalid octal escape"));
                            }
                            value = value * 8 + u16::from(next - b'0');
                        }
                        u8::try_from(value).map_err(|_| CodecError::Malformed("octal overflow"))?
                    }
                    _ => return Err(CodecError::Malformed("invalid escape")),
                });
            }
            b' ' | b'\t' if !quoted => {
                if present {
                    result.push(
                        String::from_utf8(std::mem::take(&mut word))
                            .map_err(|_| CodecError::Malformed("non-UTF-8 string"))?,
                    );
                    present = false;
                }
            }
            byte => {
                word.push(byte);
                present = true;
            }
        }
    }
    if quoted {
        return Err(CodecError::Malformed("unterminated quoted string"));
    }
    if present {
        result
            .push(String::from_utf8(word).map_err(|_| CodecError::Malformed("non-UTF-8 string"))?);
    }
    Ok(result)
}

pub fn quote(input: &str) -> String {
    let mut output = String::from("\"");
    for c in input.chars() {
        match c {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\r' => output.push_str("\\r"),
            '\n' => output.push_str("\\n"),
            '\t' => output.push_str("\\t"),
            '\0' => output.push_str("\\000"),
            c => output.push(c),
        }
    }
    output.push('"');
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn multiline_and_interleaved_event() -> Result<(), CodecError> {
        let input = b"250-version=0.4.8.13\r\n650 BW 100 200\r\n250+entry-guards=\r\n$ABC up\r\n..dot\r\n.\r\n250 OK\r\n";
        let mut codec = ControlCodec::new(&input[..], Duration::from_secs(1));
        assert_eq!(codec.read_message().await?.code, 650);
        let reply = codec.read_message().await?;
        assert_eq!(reply.code, 250);
        assert_eq!(reply.lines[1].data.as_deref(), Some("$ABC up\n.dot\n"));
        Ok(())
    }

    #[tokio::test]
    async fn multiline_event_does_not_consume_pending_response() -> Result<(), CodecError> {
        let input = b"250-version=0.4.8.13\r\n650+NEWCONSENSUS\r\nr moria1 identity digest 2026-12-04 10:00:00 128.31.0.39 9101 9131\r\ns Authority Fast Guard Running Stable V2Dir Valid\r\n.\r\n650 OK\r\n250 OK\r\n";
        let mut codec = ControlCodec::new(&input[..], Duration::from_secs(1));
        let event = codec.read_message().await?;
        assert_eq!(event.code, 650);
        assert_eq!(event.lines[0].text, "NEWCONSENSUS");
        assert!(
            event.lines[0]
                .data
                .as_ref()
                .is_some_and(|data| data.starts_with("r moria1 "))
        );
        assert_eq!(
            codec.read_message().await?.lines[0].text,
            "version=0.4.8.13"
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejects_unbounded_and_truncated_lines() {
        let input = vec![b'x'; MAX_LINE + 1];
        let mut codec = ControlCodec::new(input.as_slice(), Duration::from_secs(1));
        assert!(matches!(
            codec.read_message().await,
            Err(CodecError::TooLarge)
        ));
        let mut codec = ControlCodec::new(&b"250 OK\n"[..], Duration::from_secs(1));
        assert!(matches!(
            codec.read_message().await,
            Err(CodecError::Malformed(_))
        ));
    }

    #[tokio::test]
    async fn cancelled_reads_preserve_partial_lines_and_data_blocks()
    -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt;
        let (reader, mut writer) = tokio::io::duplex(1024);
        let mut codec = ControlCodec::new(reader, Duration::from_secs(1));
        writer
            .write_all(b"250+circuit-status=\r\n17 BUILT $ABC\r\npart")
            .await?;
        assert!(
            tokio::time::timeout(Duration::from_millis(10), codec.read_message())
                .await
                .is_err()
        );
        writer.write_all(b"ial\r\n.\r\n250 OK\r\n").await?;
        let reply = codec.read_message().await?;
        assert_eq!(
            reply.lines[0].data.as_deref(),
            Some("17 BUILT $ABC\npartial\n")
        );
        Ok(())
    }

    #[test]
    fn quoted_strings_round_trip() -> Result<(), CodecError> {
        let input = "a\" b\\\t\r\n\0";
        assert_eq!(
            words(&format!("KEY={} END", quote(input)))?,
            vec![format!("KEY={input}"), "END".into()]
        );
        assert_eq!(
            words(r#"AUTH COOKIEFILE="C:\\Tor\040Data\\cookie""#)?[1],
            "COOKIEFILE=C:\\Tor Data\\cookie"
        );
        assert!(words("\"broken").is_err());
        Ok(())
    }
}
