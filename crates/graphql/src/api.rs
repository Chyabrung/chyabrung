//! A GraphQL API on one route: [`GraphQLRoute::graphql`].

use futures_util::stream::{self, BoxStream, StreamExt};
use async_graphql::http::{WebSocket as Protocol, WsMessage};
use async_graphql::{Context, Data, EmptyMutation, EmptySubscription, Executor, ObjectType, Schema, ServerError, SubscriptionType};
use chyabrung_core::extract::read_limited;
use chyabrung_core::request::body_limit_of;
use chyabrung_core::route::{Route, RouteOptions};
use chyabrung_core::{config, Error, FromRequestParts, Html, IntoResponse, Json, Request, RequestExt, Response, Result};
use chyabrung_ws::{CloseFrame, Message, WebSocketUpgrade};
use http::request::Parts;
use http::{header, HeaderValue, Method, StatusCode};
use std::sync::Arc;

/// The GraphQL library underneath: [`async_graphql`].
pub use async_graphql as lib;

/// A GraphQL API: `route.graphql("/graphql", GraphQL::new(Query))`.
pub struct GraphQL<Q, M = EmptyMutation, S = EmptySubscription> {
    query: Q,
    mutation: M,
    subscription: S,
    depth: usize,
    complexity: usize,
    public: bool,
    origins: Vec<String>,
}

impl<Q, M, S> std::fmt::Debug for GraphQL<Q, M, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphQL").field("depth", &self.depth).field("complexity", &self.complexity).finish_non_exhaustive()
    }
}

impl<Q: ObjectType + 'static> GraphQL<Q> {
    /// An API whose clients can read the fields of `query`.
    pub fn new(query: Q) -> Self {
        Self {
            query,
            mutation: EmptyMutation,
            subscription: EmptySubscription,
            depth: 15,
            complexity: 1000,
            public: false,
            origins: Vec::new(),
        }
    }
}

impl<Q: ObjectType + 'static, M: ObjectType + 'static, S: SubscriptionType + 'static> GraphQL<Q, M, S> {
    /// What clients can change.
    pub fn mutation<N: ObjectType + 'static>(self, mutation: N) -> GraphQL<Q, N, S> {
        GraphQL {
            query: self.query,
            mutation,
            subscription: self.subscription,
            depth: self.depth,
            complexity: self.complexity,
            public: self.public,
            origins: self.origins,
        }
    }

    /// What clients can follow over a WebSocket.
    pub fn subscription<N: SubscriptionType + 'static>(self, subscription: N) -> GraphQL<Q, M, N> {
        GraphQL {
            query: self.query,
            mutation: self.mutation,
            subscription,
            depth: self.depth,
            complexity: self.complexity,
            public: self.public,
            origins: self.origins,
        }
    }

    /// How many levels a query may be nested (default: 15).
    pub fn max_depth(mut self, levels: usize) -> Self {
        self.depth = levels;
        self
    }

    /// How many fields a query may ask for (default: 1000).
    pub fn max_complexity(mut self, fields: usize) -> Self {
        self.complexity = fields;
        self
    }

    /// Show the explorer page and answer questions about the schema in
    /// production too, not only in development.
    pub fn public(mut self) -> Self {
        self.public = true;
        self
    }

    /// Also accept subscriptions from pages on this address, for a frontend on
    /// another domain: `.allow_origin("https://app.example.com")`.
    pub fn allow_origin(mut self, origin: impl Into<String>) -> Self {
        self.origins.push(origin.into());
        self
    }

    /// The schema as text (SDL), for tools that generate code from it.
    pub fn sdl(self) -> String {
        self.build().schema.sdl()
    }

    fn build(self) -> Api<Q, M, S> {
        let open = self.public || config::is_local();
        let mut schema = Schema::build(self.query, self.mutation, self.subscription)
            .limit_depth(self.depth)
            .limit_complexity(self.complexity);
        if !open {
            schema = schema.disable_introspection().disable_suggestions();
        }
        Api { schema: schema.finish(), open, origins: self.origins.into() }
    }
}

/// Adds [`graphql`](Self::graphql) to [`Route`]. It is in the prelude.
pub trait GraphQLRoute {
    /// Add a [`GraphQL`] API: `route.graphql("/graphql", GraphQL::new(Query))`.
    /// Queries are sent with `POST`; `GET` opens subscriptions and, in
    /// development, a page to try queries on. `.middleware(...)` protects all
    /// of them.
    fn graphql<Q, M, S>(&mut self, path: &str, api: GraphQL<Q, M, S>) -> RouteOptions<'_>
    where
        Q: ObjectType + 'static,
        M: ObjectType + 'static,
        S: SubscriptionType + 'static;
}

impl GraphQLRoute for Route {
    fn graphql<Q, M, S>(&mut self, path: &str, api: GraphQL<Q, M, S>) -> RouteOptions<'_>
    where
        Q: ObjectType + 'static,
        M: ObjectType + 'static,
        S: SubscriptionType + 'static,
    {
        let api = api.build();
        let page = api.clone();
        self.get_and_post(path, move |req: Request| page.clone().get(req), move |req: Request| api.clone().post(req))
    }
}

struct Api<Q, M, S> {
    schema: Schema<Q, M, S>,
    open: bool,
    origins: Arc<[String]>,
}

impl<Q, M, S> Clone for Api<Q, M, S> {
    fn clone(&self) -> Self {
        Self { schema: self.schema.clone(), open: self.open, origins: self.origins.clone() }
    }
}

/// The request a query came with, for [`extract`].
struct Visitor(Parts);

/// Read something from the request in a resolver, as a handler argument would:
/// `let user: Auth<User> = graphql::extract(ctx).await?`. Arguments of
/// `#[graphql::object]` methods do this for you.
pub async fn extract<T: FromRequestParts>(ctx: &Context<'_>) -> Result<T> {
    let mut parts = match ctx.data_opt::<Visitor>() {
        Some(Visitor(parts)) => parts.clone(),
        None => return Err(Error::internal("This GraphQL query did not come from a request")),
    };
    T::from_request_parts(&mut parts).await
}

/// Turn an error into what the client may see.
fn show(error: &mut ServerError) {
    let Some(source) = error.source.take() else { return };
    let (status, code, message, details) = match source.downcast_ref::<Error>() {
        Some(e) => (e.status(), e.code().to_string(), e.message().to_string(), e.details().cloned()),
        None => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error".to_string(), error.message.clone(), None),
    };
    let failed = status.is_server_error();
    if failed {
        tracing::error!(status = status.as_u16(), code = %code, path = ?error.path, "{message}");
    }
    let hide = failed && !config::is_dev();
    error.message = if hide { status.canonical_reason().unwrap_or("Server Error").to_string() } else { message };
    let extensions = error.extensions.get_or_insert_with(Default::default);
    extensions.set("code", code);
    extensions.set("status", status.as_u16());
    if let (false, Some(Ok(details))) = (hide, details.map(async_graphql::to_value)) {
        extensions.set("details", details);
    }
}

fn shown(mut res: async_graphql::Response) -> async_graphql::Response {
    res.errors.iter_mut().for_each(show);
    res
}

impl<Q: ObjectType + 'static, M: ObjectType + 'static, S: SubscriptionType + 'static> Executor for Api<Q, M, S> {
    async fn execute(&self, request: async_graphql::Request) -> async_graphql::Response {
        shown(self.schema.execute(request).await)
    }

    fn execute_stream(&self, request: async_graphql::Request, data: Option<Arc<Data>>) -> BoxStream<'static, async_graphql::Response> {
        Box::pin(Executor::execute_stream(&self.schema, request, data).map(shown))
    }
}

/// An error in the shape GraphQL clients expect.
fn refuse(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let body = serde_json::json!({ "errors": [{
        "message": message.into(),
        "extensions": { "code": code, "status": status.as_u16() },
    }] });
    (status, Json(body)).into_response()
}

impl<Q: ObjectType + 'static, M: ObjectType + 'static, S: SubscriptionType + 'static> Api<Q, M, S> {
    async fn post(self, req: Request) -> Response {
        // Forms can't send JSON, so another website can't post a query with the
        // visitor's cookies.
        let json = req.header("content-type").and_then(|c| c.split(';').next()).is_some_and(|c| {
            let c = c.trim();
            c.eq_ignore_ascii_case("application/json") || c.eq_ignore_ascii_case("application/graphql-response+json")
        });
        if !json {
            return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type", "Send the query as JSON, with `Content-Type: application/json`");
        }
        let limit = body_limit_of(req.extensions());
        let (parts, body) = req.into_parts();
        let body = match read_limited(body, limit).await {
            Ok(body) => body,
            Err(e) => return refuse(e.status(), e.code(), e.message()),
        };
        let query: async_graphql::Request = match serde_json::from_slice(&body) {
            Ok(query) => query,
            Err(e) => return refuse(StatusCode::BAD_REQUEST, "bad_request", format!("Send one query, like {{\"query\": \"{{ posts {{ title }} }}\"}} ({e})")),
        };
        let mut res = self.execute(query.data(Visitor(parts))).await;
        let headers = std::mem::take(&mut res.http_headers);
        let mut out = Json(res).into_response();
        out.headers_mut().extend(headers);
        out.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
        out
    }

    async fn get(self, req: Request) -> Response {
        let (mut parts, _) = req.into_parts();
        if parts.headers.contains_key(header::UPGRADE) {
            return match WebSocketUpgrade::from_request_parts(&mut parts).await {
                Ok(ws) => self.follow(ws, parts),
                Err(e) => e.into_response(),
            };
        }
        if self.open && parts.method == Method::GET {
            return Html(explorer()).into_response();
        }
        let mut res = refuse(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "Send queries with POST");
        res.headers_mut().insert(header::ALLOW, HeaderValue::from_static("POST"));
        res
    }

    fn follow(self, ws: WebSocketUpgrade, parts: Parts) -> Response {
        let offered = parts.headers.get(header::SEC_WEBSOCKET_PROTOCOL).and_then(|v| v.to_str().ok()).unwrap_or("");
        let Ok(protocol) = offered.split(',').next().unwrap_or("").trim().parse() else {
            return refuse(StatusCode::BAD_REQUEST, "bad_request", "Subscriptions need the WebSocket protocol `graphql-transport-ws`");
        };
        let ws = self.origins.iter().fold(ws, |ws, origin| ws.allow_origin(origin));
        ws.on_upgrade(move |mut socket| async move {
            let mut data = Data::default();
            data.insert(Visitor(parts));
            let (to_api, from_client) = tokio::sync::mpsc::channel::<String>(256);
            let from_client = stream::unfold(from_client, |mut rx| async move { Some((rx.recv().await?, rx)) });
            let answers = Protocol::new(self, from_client, protocol).connection_data(data);
            let mut answers = std::pin::pin!(answers);
            loop {
                tokio::select! {
                    message = socket.recv() => match message {
                        // A client that sends faster than it is served is let go.
                        Some(Ok(Message::Text(text))) => if to_api.try_send(text).is_err() { break },
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        _ => break,
                    },
                    answer = answers.next() => match answer {
                        Some(WsMessage::Text(text)) => if socket.send_text(text).await.is_err() { break },
                        Some(WsMessage::Close(code, reason)) => {
                            let frame = CloseFrame { code: code.into(), reason: reason.into() };
                            let _ = socket.send(Message::Close(Some(frame))).await;
                            break;
                        }
                        None => break,
                    },
                }
            }
        })
    }
}

/// GraphiQL, with the CSRF token sent along.
fn explorer() -> String {
    r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>GraphQL</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/graphiql@3.9.0/graphiql.min.css" integrity="sha384-QMux00XgRtwRLSYIY3kw2rj1ovk5AuuliAchk+HSQbqdbGFnz9GYuqIlOqxhwCE2" crossorigin="anonymous">
<style>body{margin:0} #graphiql{height:100dvh}</style>
</head>
<body>
<div id="graphiql"></div>
<script src="https://cdn.jsdelivr.net/npm/react@18.3.1/umd/react.production.min.js" integrity="sha384-DGyLxAyjq0f9SPpVevD6IgztCFlnMF6oW/XQGmfe+IsZ8TqEiDrcHkMLKI6fiB/Z" crossorigin="anonymous"></script>
<script src="https://cdn.jsdelivr.net/npm/react-dom@18.3.1/umd/react-dom.production.min.js" integrity="sha384-gTGxhz21lVGYNMcdJOyq01Edg0jhn/c22nsx0kyqP0TxaV5WVdsSH1fSDUf5YJj1" crossorigin="anonymous"></script>
<script src="https://cdn.jsdelivr.net/npm/graphiql@3.9.0/graphiql.min.js" integrity="sha384-8NGfVj4CVlqHajlZj+bPJT4thxPMHMJYn7DWK2CvtopLd02E7qsPHazniBYvVjOO" crossorigin="anonymous"></script>
<script>
const url = location.origin + location.pathname;
const fetcher = GraphiQL.createFetcher({
  url,
  subscriptionUrl: url.replace(/^http/, "ws"),
  fetch: (to, options) => {
    const token = /(?:^|; )chy_csrf=([^;]*)/.exec(document.cookie);
    return fetch(to, { ...options, headers: { ...options.headers, ...(token && { "X-CSRF-Token": token[1] }) } });
  },
});
ReactDOM.createRoot(document.getElementById("graphiql")).render(
  React.createElement(GraphiQL, { fetcher, defaultQuery: "# Write a query and press Ctrl+Enter. Ctrl+Space shows what you can ask for.\n{\n  __typename\n}\n" }),
);
</script>
</body>
</html>"##
        .to_string()
}
