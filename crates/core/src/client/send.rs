//! Sending: hooks, fakes, timeouts and retries.

use crate::client::body::{fields_as_json, sent_files, Body, Payload};
use crate::client::settings::Transport;
use crate::client::fake::{Answer, FakeState, Request};
use crate::client::response::{Chunks, Head};
use crate::client::{url, Client, Error, PendingRequest, Response, StreamedResponse};
use bytes::Bytes;
use futures_util::stream::StreamExt;
use http::header::{CONTENT_TYPE, RETRY_AFTER, USER_AGENT};
use http::HeaderValue;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::time::Instant;

pub(crate) async fn buffered(request: PendingRequest) -> Result<Response, Error> {
    match run(request, false).await? {
        Received::Whole(r) => Ok(r),
        Received::Streaming(s) => s.into_response().await,
    }
}

pub(crate) async fn streamed(request: PendingRequest) -> Result<StreamedResponse, Error> {
    match run(request, true).await? {
        Received::Streaming(s) => Ok(*s),
        Received::Whole(_) => Err(Error::invalid("The answer was not streamed")),
    }
}

enum Received {
    Whole(Response),
    Streaming(Box<StreamedResponse>),
}

async fn run(request: PendingRequest, stream: bool) -> Result<Received, Error> {
    let client = request.client.clone().unwrap_or_else(Client::current);
    let started = Instant::now();
    // Waits that a fake skips still count, so tests see the same outcome.
    let mut skipped = Duration::ZERO;
    let must_succeed = request.ensure_successful || request.retry.is_some();
    let mut transport = None;
    let mut attempt = 1;
    loop {
        let left = request.total_timeout.map(|total| total.saturating_sub(started.elapsed() + skipped));
        let mut faked = false;
        let result = send_once(&request, &client, &mut transport, Mode { stream, must_succeed, left }, &mut faked).await;
        let error = match result {
            Ok(received) => return Ok(received),
            Err(e) => e,
        };
        let Some(retry) = request.retry.as_ref().filter(|r| attempt < r.attempts) else { return Err(error) };
        let again = matches!(error, Error::Connection(_) | Error::Status(_))
            && request.retry_when.as_ref().is_none_or(|check| check(&error, attempt));
        if !again {
            return Err(error);
        }
        let left = request.total_timeout.map(|total| total.saturating_sub(started.elapsed() + skipped));
        let mut delay = retry.backoff.after(attempt);
        if let Some(asked) = error.response().and_then(retry_after) {
            if asked > left.unwrap_or(request.timeout.unwrap_or(client.timeout)) {
                return Err(error);
            }
            delay = delay.max(asked);
        }
        if left.is_some_and(|left| delay >= left) {
            return Err(error);
        }
        if faked {
            skipped += delay;
        } else {
            tokio::time::sleep(delay).await;
        }
        attempt += 1;
    }
}

struct Mode {
    stream: bool,
    must_succeed: bool,
    /// What is left of the total timeout.
    left: Option<Duration>,
}

async fn send_once(
    template: &PendingRequest,
    client: &Client,
    transport: &mut Option<(Vec<Transport>, reqwest::Client)>,
    mode: Mode,
    faked: &mut bool,
) -> Result<Received, Error> {
    let mut request = template.clone();
    for hook in &client.before_sending {
        request = hook(request);
    }
    if let Some(mistake) = request.mistake {
        return Err(mistake);
    }
    let url = request.url()?;
    let shown_url = url::shown(&url, request.redact_url);
    let method = request.method.clone();
    let begun = Instant::now();

    let limit = request.timeout.unwrap_or(client.timeout);
    let limit = mode.left.map_or(limit, |left| left.min(limit));
    let exchange = exchange(request, client, transport, &mode, limit, (url, shown_url.clone()), faked);
    let result = exchange.await;

    let ms = begun.elapsed().as_millis() as u64;
    let status = match &result {
        Ok(Received::Whole(r)) => Ok(r.status()),
        Ok(Received::Streaming(s)) => Ok(s.status()),
        Err(Error::Status(r)) => Ok(r.status()),
        Err(e) => Err(e),
    };
    match status {
        Ok(s) => tracing::debug!(target: "chyabrung::http::client", %method, url = %shown_url, status = s.as_u16(), duration_ms = ms, "request sent"),
        Err(e) => tracing::debug!(target: "chyabrung::http::client", %method, url = %shown_url, error = %e, duration_ms = ms, "request failed"),
    }
    result
}

async fn exchange(
    request: PendingRequest,
    client: &Client,
    transport: &mut Option<(Vec<Transport>, reqwest::Client)>,
    mode: &Mode,
    limit: Duration,
    (url, shown_url): (reqwest::Url, String),
    faked: &mut bool,
) -> Result<Received, Error> {
    let body = Body::new(&request.payload, &request.attachments)?;
    let mut headers = request.headers;
    if let Some(ct) = body.content_type.as_deref().filter(|_| body.multipart || !headers.contains_key(CONTENT_TYPE)) {
        let ct = HeaderValue::from_str(ct).map_err(|_| Error::invalid("The content type has a character that is not allowed"))?;
        headers.insert(CONTENT_TYPE, ct);
    }
    if !headers.contains_key(USER_AGENT) {
        let name = HeaderValue::from_str(&client.user_agent)
            .map_err(|_| Error::invalid("The client's user agent has a character that is not allowed"))?;
        headers.insert(USER_AGENT, name);
    }

    let fake = FakeState::current();
    let mut recorder = None;
    if let Some(fake) = &fake {
        let is_json = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("json"));
        let bytes = body.clone().into_bytes().await?;
        let data = match &request.payload {
            Payload::Form(fields) => fields_as_json(fields),
            _ if !request.attachments.is_empty() => fields_as_json(&[]),
            _ if is_json => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => serde_json::Value::Null,
        };
        let files = sent_files(&request.attachments).await?;
        let sent = Request::new(request.method.clone(), url.to_string(), shown_url.clone(), headers.clone(), bytes, data, files);
        let index = fake.record(sent.clone());
        match fake.answer(&sent)? {
            Answer::Reply(reply) => {
                *faked = true;
                let head = Head { status: reply.status, headers: reply.headers, url, shown_url };
                let whole = Response::new(head.clone(), reply.body.clone());
                fake.record_response(index, whole.clone());
                return finish(client, mode, whole, |_| {
                    let lines: Vec<_> = reply.body.split_inclusive(|b| *b == b'\n').map(Bytes::copy_from_slice).map(Ok).collect();
                    StreamedResponse { head, chunks: Chunks(futures_util::stream::iter(lines).boxed()) }
                });
            }
            Answer::Failed => {
                *faked = true;
                return Err(Error::connection(format!("The request to {shown_url} failed: the fake says so")));
            }
            Answer::Live => recorder = Some((fake.clone(), index)),
        }
    }

    let same = |a: &[Transport], b: &[Transport]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
    let connections = match transport {
        Some((settings, c)) if same(settings, &request.transport) => c.clone(),
        _ => {
            let c = client.connections(&request.transport)?;
            *transport = Some((request.transport.clone(), c.clone()));
            c
        }
    };
    let mut builder = connections.request(request.method, url).headers(headers);
    if let Some(body) = body.into_transport().await? {
        builder = builder.body(body);
    }
    let deadline = Instant::now() + limit;
    let late = {
        let shown_url = shown_url.clone();
        move || Error::timeout(format!("{shown_url} did not answer within {limit:?}"))
    };
    let answer = in_time(deadline, &late, async { builder.send().await.map_err(|e| Error::transport(e, &shown_url)) }).await?;
    let shown_url = match url::shown(answer.url(), request.redact_url) {
        after_redirects if !request.redact_url => after_redirects,
        _ => shown_url,
    };
    let head = Head { status: answer.status(), headers: answer.headers().clone(), url: answer.url().clone(), shown_url: shown_url.clone() };
    let pieces = futures_util::stream::try_unfold(answer, move |mut answer| {
        let shown_url = shown_url.clone();
        async move {
            let chunk = answer.chunk().await.map_err(|e| Error::transport(e, &shown_url))?;
            Ok::<_, Error>(chunk.map(|c| (c, answer)))
        }
    });

    if mode.stream && (head.status.is_success() || !mode.must_succeed) {
        let whole = Response::new(head.clone(), Bytes::new());
        if let Some((fake, index)) = recorder {
            fake.record_response(index, whole.clone());
        }
        return finish(client, mode, whole, |_| {
            // From here on the timeout is for each piece, not for everything.
            let pieces = futures_util::stream::unfold(Some((Box::pin(pieces), late)), move |state| async move {
                let (mut pieces, late) = state?;
                match in_time(Instant::now() + limit, &late, async { pieces.next().await.transpose() }).await {
                    Ok(Some(chunk)) => Some((Ok(chunk), Some((pieces, late)))),
                    Ok(None) => None,
                    Err(e) => Some((Err(e), None)),
                }
            });
            StreamedResponse { head, chunks: Chunks(pieces.boxed()) }
        });
    }
    let body = in_time(deadline, &late, Chunks(pieces.boxed()).collect_all()).await?;
    let whole = Response::new(head, body);
    if let Some((fake, index)) = recorder {
        fake.record_response(index, whole.clone());
    }
    finish(client, mode, whole, |whole| {
        let chunks = Chunks(futures_util::stream::iter([Ok(whole.bytes().clone())]).boxed());
        StreamedResponse { head: whole.head_ref().clone(), chunks }
    })
}

/// Run the hooks and check the status.
fn finish(client: &Client, mode: &Mode, whole: Response, stream: impl FnOnce(&Response) -> StreamedResponse) -> Result<Received, Error> {
    for hook in &client.after_response {
        hook(&whole);
    }
    if mode.must_succeed && !whole.successful() {
        return Err(Error::Status(whole));
    }
    Ok(if mode.stream { Received::Streaming(Box::new(stream(&whole))) } else { Received::Whole(whole) })
}

async fn in_time<T>(deadline: Instant, late: &impl Fn() -> Error, work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    tokio::time::timeout_at(deadline, work).await.unwrap_or_else(|_| Err(late()))
}

/// How long a busy server asks to wait.
fn retry_after(response: &Response) -> Option<Duration> {
    if !matches!(response.status().as_u16(), 429 | 503) {
        return None;
    }
    let value = response.headers().get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let at = httpdate::parse_http_date(value).ok()?;
    Some(at.duration_since(SystemTime::now()).unwrap_or_default())
}
