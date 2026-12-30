//! Reading server-sent events.

use crate::client::{Chunks, Error};
use futures_util::stream::Stream;
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};

/// One received server-sent event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerEvent {
    name: String,
    data: String,
    id: String,
}

impl ServerEvent {
    /// The data.
    pub fn data(&self) -> &str {
        &self.data
    }
    /// The data's JSON as a struct, or as a `serde_json::Value`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, Error> {
        serde_json::from_str(&self.data).map_err(|e| {
            let start: String = self.data.chars().take(200).collect();
            Error::decode(format!("The event is not the expected JSON ({e}): {start}"))
        })
    }
    /// The kind of event; `message` when the server doesn't name it.
    pub fn name(&self) -> &str {
        if self.name.is_empty() {
            "message"
        } else {
            &self.name
        }
    }
    /// The last id the server sent, or an empty text.
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// The server-sent events of a [`StreamedResponse`](crate::client::StreamedResponse):
/// a stream of [`ServerEvent`].
///
/// ```no_run
/// # use chyabrung_core::client;
/// use futures_util::TryStreamExt;
///
/// # async fn run(url: &str) -> chyabrung_core::Result<()> {
/// let mut events = client::get(url).ensure_successful().stream().await?.events();
/// while let Some(event) = events.try_next().await? {
///     println!("{}", event.data());
/// }
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Events {
    chunks: Chunks,
    parser: Parser,
}

impl Events {
    pub(crate) fn new(chunks: Chunks) -> Self {
        Self { chunks, parser: Parser::default() }
    }
}

impl Stream for Events {
    type Item = Result<ServerEvent, Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if let Some(event) = self.parser.ready.pop_front() {
                return Poll::Ready(Some(Ok(event)));
            }
            match Pin::new(&mut self.chunks).poll_next(cx) {
                Poll::Ready(Some(Ok(chunk))) => self.parser.read(&chunk),
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e))),
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[derive(Debug, Default)]
struct Parser {
    line: Vec<u8>,
    /// The last byte was `\r`; a `\n` after it belongs to the same line end.
    after_cr: bool,
    started: bool,
    event: ServerEvent,
    has_data: bool,
    ready: VecDeque<ServerEvent>,
}

impl Parser {
    fn read(&mut self, chunk: &[u8]) {
        for &byte in chunk {
            let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
            match byte {
                b'\n' if after_cr => {}
                b'\n' | b'\r' => self.end_line(),
                _ => self.line.push(byte),
            }
        }
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        let mut line = String::from_utf8_lossy(&line);
        if !std::mem::replace(&mut self.started, true) {
            if let Some(rest) = line.strip_prefix('\u{feff}') {
                line = rest.to_string().into();
            }
        }
        if line.is_empty() {
            let id = self.event.id.clone();
            let event = std::mem::replace(&mut self.event, ServerEvent { id, ..ServerEvent::default() });
            if std::mem::take(&mut self.has_data) {
                self.ready.push_back(event);
            }
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => {
                if self.has_data {
                    self.event.data.push('\n');
                }
                self.has_data = true;
                self.event.data.push_str(value);
            }
            "event" => self.event.name = value.to_string(),
            "id" if !value.contains('\0') => self.event.id = value.to_string(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chunks: &[&[u8]]) -> Vec<(String, String, String)> {
        let mut p = Parser::default();
        chunks.iter().for_each(|c| p.read(c));
        p.ready.iter().map(|e| (e.name().into(), e.data().into(), e.id().into())).collect()
    }
    fn event(name: &str, data: &str, id: &str) -> (String, String, String) {
        (name.into(), data.into(), id.into())
    }

    #[test]
    fn parses_events() {
        let text = "\u{feff}: hello\nid: 1\nevent: add\ndata: a\ndata:b\n\ndata\n\nevent: ignored\n\ndata: {\"n\":1}\n\ndata: unfinished\n";
        let expected = [event("add", "a\nb", "1"), event("message", "", "1"), event("message", "{\"n\":1}", "1")];
        assert_eq!(parse(&[text.as_bytes()]), expected);
        assert_eq!(parse(&[text.replace('\n', "\r\n").as_bytes()]), expected);
        assert_eq!(parse(&[text.replace('\n', "\r").as_bytes()]), expected);
        let bytewise: Vec<&[u8]> = text.as_bytes().chunks(1).collect();
        assert_eq!(parse(&bytewise), expected);
    }

    #[test]
    fn text_split_inside_a_character() {
        let text = "data: नमस्ते\r\n\r\n".as_bytes();
        for cut in 0..text.len() {
            let (a, b) = text.split_at(cut);
            assert_eq!(parse(&[a, b]), [event("message", "नमस्ते", "")]);
        }
    }
}
