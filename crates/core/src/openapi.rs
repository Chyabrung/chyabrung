//! OpenAPI 3.1: a spec generated from your routes, served with Swagger UI.
//!
//! ```no_run
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_core::openapi::OpenApi;
//! App::new()
//!     .routes(|route| {
//!         route.get("/ping", || async { "pong" });
//!     })
//!     .openapi(OpenApi::new("My API", "1.0.0")); // GET /docs and GET /openapi.json
//! ```
//!
//! Every route appears in the spec with its method, path and path
//! parameters. Methods of a `#[controller]` are documented in more detail,
//! read from the handler's signature: the doc comment (summary and description), the request body
//! (`Json<T>`, `Form<T>`, `Multipart`), query parameters (`Query<T>`), typed
//! path parameters (`Path<T>`), authentication (`Auth`), validation (an input type
//! adds a `422` response) and the response body (`Json<T>`).
//!
//! Types describe themselves through [`ToSchema`]. `#[derive(Validate)]` and
//! `#[model]` implement it for you (validation rules become schema
//! constraints); other types use `#[derive(ToSchema)]`. A type without a
//! schema is documented as "any JSON".
//!
//! Other routes can be described by hand with
//! [`RouteOptions::doc`](crate::RouteOptions::doc), and `.doc(|d| d.hidden())`
//! leaves a route out.

use crate::response::Json;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

/// Schemas collected while building a spec (`#/components/schemas/...`).
#[derive(Debug, Default)]
pub struct Components {
    schemas: BTreeMap<String, Value>,
}

impl Components {
    /// Register a named schema (built once by `build`) and return a `$ref` to it.
    pub fn named(&mut self, name: &str, build: impl FnOnce(&mut Self) -> Value) -> Value {
        if !self.schemas.contains_key(name) {
            // Placeholder first, so recursive types terminate.
            self.schemas.insert(name.to_string(), Value::Null);
            let schema = build(self);
            self.schemas.insert(name.to_string(), schema);
        }
        json!({ "$ref": format!("#/components/schemas/{name}") })
    }

    /// Follow a `$ref` to its schema (or return the schema itself).
    pub fn resolve<'a>(&'a self, schema: &'a Value) -> &'a Value {
        match schema.get("$ref").and_then(Value::as_str).and_then(|r| r.strip_prefix("#/components/schemas/")) {
            Some(name) => self.schemas.get(name).unwrap_or(schema),
            None => schema,
        }
    }

    /// The collected schemas.
    pub fn schemas(&self) -> &BTreeMap<String, Value> {
        &self.schemas
    }
}

/// A type that can describe itself as a JSON Schema.
///
/// Implemented for primitives, `String`, `Option`, `Vec`, maps and
/// `serde_json::Value`; derived by `#[derive(ToSchema)]`, `#[derive(Validate)]`
/// and `#[model]`.
pub trait ToSchema {
    /// The schema, or a `$ref` registered in `components`.
    fn schema(components: &mut Components) -> Value;
}

/// The schema of `T`.
pub fn schema_of<T: ToSchema + ?Sized>(components: &mut Components) -> Value {
    T::schema(components)
}

macro_rules! prim {
    ($($t:ty => $json:tt),* $(,)?) => {
        $(impl ToSchema for $t {
            fn schema(_: &mut Components) -> Value { json!($json) }
        })*
    };
}

prim! {
    bool => {"type": "boolean"},
    i8 => {"type": "integer", "format": "int32"},
    i16 => {"type": "integer", "format": "int32"},
    i32 => {"type": "integer", "format": "int32"},
    i64 => {"type": "integer", "format": "int64"},
    isize => {"type": "integer", "format": "int64"},
    u8 => {"type": "integer", "format": "int32", "minimum": 0},
    u16 => {"type": "integer", "format": "int32", "minimum": 0},
    u32 => {"type": "integer", "format": "int64", "minimum": 0},
    u64 => {"type": "integer", "format": "int64", "minimum": 0},
    usize => {"type": "integer", "format": "int64", "minimum": 0},
    f32 => {"type": "number", "format": "float"},
    f64 => {"type": "number", "format": "double"},
    char => {"type": "string", "minLength": 1, "maxLength": 1},
    String => {"type": "string"},
    str => {"type": "string"},
    Value => {},
    () => {"type": "null"},
}

impl<T: ToSchema + ?Sized> ToSchema for &T {
    fn schema(c: &mut Components) -> Value {
        T::schema(c)
    }
}
impl<T: ToSchema + ?Sized> ToSchema for Box<T> {
    fn schema(c: &mut Components) -> Value {
        T::schema(c)
    }
}
impl<T: ToSchema + ?Sized> ToSchema for std::sync::Arc<T> {
    fn schema(c: &mut Components) -> Value {
        T::schema(c)
    }
}
impl<T: ToSchema> ToSchema for Option<T> {
    fn schema(c: &mut Components) -> Value {
        nullable(T::schema(c))
    }
}
impl<T: ToSchema> ToSchema for Vec<T> {
    fn schema(c: &mut Components) -> Value {
        json!({ "type": "array", "items": T::schema(c) })
    }
}
impl<T: ToSchema> ToSchema for [T] {
    fn schema(c: &mut Components) -> Value {
        json!({ "type": "array", "items": T::schema(c) })
    }
}
impl<T: ToSchema, S> ToSchema for HashMap<String, T, S> {
    fn schema(c: &mut Components) -> Value {
        json!({ "type": "object", "additionalProperties": T::schema(c) })
    }
}
impl<T: ToSchema> ToSchema for BTreeMap<String, T> {
    fn schema(c: &mut Components) -> Value {
        json!({ "type": "object", "additionalProperties": T::schema(c) })
    }
}
impl<T: ToSchema> ToSchema for Json<T> {
    fn schema(c: &mut Components) -> Value {
        T::schema(c)
    }
}

/// Allow `null` in addition to `schema`.
pub fn nullable(schema: Value) -> Value {
    match schema.get("type").and_then(Value::as_str) {
        Some(t) if schema.get("$ref").is_none() => {
            let mut s = schema.clone();
            s["type"] = json!([t, "null"]);
            s
        }
        _ => json!({ "anyOf": [schema, { "type": "null" }] }),
    }
}

/// Add a `min`/`max` rule to a schema the way `#[validate(min, max)]` means
/// it: a length for strings, a count for arrays, a value for numbers.
pub fn constrain(mut schema: Value, min: Option<f64>, max: Option<f64>) -> Value {
    let types: Vec<String> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
        _ => return schema,
    };
    let (lo, hi) = if types.iter().any(|t| t == "string") {
        ("minLength", "maxLength")
    } else if types.iter().any(|t| t == "array") {
        ("minItems", "maxItems")
    } else if types.iter().any(|t| t == "integer" || t == "number") {
        ("minimum", "maximum")
    } else {
        return schema;
    };
    let num = |n: f64| if n.fract() == 0.0 { json!(n as i64) } else { json!(n) };
    if let Some(n) = min {
        schema[lo] = num(n);
    }
    if let Some(n) = max {
        schema[hi] = num(n);
    }
    schema
}

/// Set a key on a schema, unless it is a `$ref` (whose siblings tools ignore).
pub fn annotate(mut schema: Value, key: &str, value: Value) -> Value {
    if schema.get("$ref").is_some() {
        if key == "description" {
            return json!({ "allOf": [schema], "description": value });
        }
        return schema;
    }
    if let Some(o) = schema.as_object_mut() {
        o.insert(key.to_string(), value);
    }
    schema
}

/// Change the schema of the items of an array.
pub fn each(mut schema: Value, change: impl FnOnce(Value) -> Value) -> Value {
    if schema.get("items").is_some() {
        schema["items"] = change(schema["items"].take());
    }
    schema
}

/// List the values a `one_of` rule allows, on the items of an array.
pub fn one_of(mut schema: Value, values: Value) -> Value {
    if schema.get("type").is_some_and(|t| t == "array" || t.as_array().is_some_and(|t| t.iter().any(|t| t == "array"))) {
        schema["items"] = annotate(schema["items"].take(), "enum", values);
        return schema;
    }
    let mut values = values;
    let optional = schema.get("type").and_then(Value::as_array).is_some_and(|t| t.iter().any(|t| t == "null"));
    if let Some(list) = values.as_array_mut().filter(|_| optional) {
        list.push(Value::Null);
    }
    annotate(schema, "enum", values)
}

/// A function returning a schema; non-capturing closures coerce to it.
pub type SchemaFn = fn(&mut Components) -> Value;

/// OpenAPI details of one route. Built by `#[controller]`, or by hand with
/// [`RouteOptions::doc`](crate::RouteOptions::doc).
#[derive(Clone, Debug, Default)]
pub struct RouteDoc {
    summary: Option<String>,
    description: Option<String>,
    tags: Vec<String>,
    operation_id: Option<String>,
    body: Option<(&'static str, Option<SchemaFn>)>,
    query: Option<SchemaFn>,
    path_params: Vec<SchemaFn>,
    response: Option<(u16, &'static str, Option<SchemaFn>)>,
    auth: bool,
    validated: bool,
    deprecated: bool,
    hidden: bool,
    /// What the route allows for its parameters (`.where_number("id")`).
    param_rules: Vec<(String, Value)>,
    /// The header with the version, its value, and whether it is required.
    version_header: Option<(String, String, bool)>,
}

impl RouteDoc {
    pub(crate) fn param_rule(&mut self, name: &str, schema: Value) {
        self.param_rules.retain(|(n, _)| n != name);
        self.param_rules.push((name.to_string(), schema));
    }
    pub(crate) fn version_header(&mut self, header: &str, version: &str, required: bool) {
        self.version_header = Some((header.to_string(), version.to_string(), required));
    }
    /// Short summary (the first line of a handler's doc comment).
    pub fn summary(mut self, s: impl Into<String>) -> Self {
        self.summary = Some(s.into()).filter(|s: &String| !s.is_empty());
        self
    }
    /// Longer description (Markdown).
    pub fn description(mut self, s: impl Into<String>) -> Self {
        self.description = Some(s.into()).filter(|s: &String| !s.is_empty());
        self
    }
    /// Group the route under a tag (Swagger UI shows one section per tag).
    pub fn tag(mut self, t: impl Into<String>) -> Self {
        let t = t.into();
        if !self.tags.contains(&t) {
            self.tags.push(t);
        }
        self
    }
    /// The `operationId` (defaults to the handler name).
    pub fn operation_id(mut self, id: impl Into<String>) -> Self {
        self.operation_id = Some(id.into());
        self
    }
    /// A JSON request body.
    pub fn json_body(self, schema: SchemaFn) -> Self {
        self.body("application/json", Some(schema))
    }
    /// A request body with a content type and an optional schema.
    pub fn body(mut self, content_type: &'static str, schema: Option<SchemaFn>) -> Self {
        self.body = Some((content_type, schema));
        self
    }
    /// Query parameters, one per property of the schema.
    pub fn query(mut self, schema: SchemaFn) -> Self {
        self.query = Some(schema);
        self
    }
    /// Types of the path parameters, in the order they appear in the path.
    pub fn path_param(mut self, schema: SchemaFn) -> Self {
        self.path_params.push(schema);
        self
    }
    /// The success response (default: `200`, no schema).
    pub fn response(mut self, status: u16, content_type: &'static str, schema: Option<SchemaFn>) -> Self {
        self.response = Some((status, content_type, schema));
        self
    }
    /// A JSON success response.
    pub fn json_response(self, status: u16, schema: SchemaFn) -> Self {
        self.response(status, "application/json", Some(schema))
    }
    /// The route needs a logged-in user (`Authorization: Bearer ...`, adds a `401`).
    pub fn auth(mut self) -> Self {
        self.auth = true;
        self
    }
    /// The input is validated (adds a `422` response).
    pub fn validated(mut self) -> Self {
        self.validated = true;
        self
    }
    /// Mark the route as deprecated.
    pub fn deprecated(mut self) -> Self {
        self.deprecated = true;
        self
    }
    /// Leave the route out of the spec.
    pub fn hidden(mut self) -> Self {
        self.hidden = true;
        self
    }
}

/// Swagger UI is loaded from a CDN at this exact version, and the browser
/// checks each file against its hash (Subresource Integrity), so a changed or
/// compromised file on the CDN is refused instead of running on your domain.
/// To upgrade: change the version and recompute both hashes with
/// `curl -s <url> | openssl dgst -sha384 -binary | openssl base64 -A`.
const SWAGGER_UI_VERSION: &str = "5.36.0";
const SWAGGER_UI_CSS_SRI: &str = "sha384-z/AtSaOHGn5MJ5auAHXUypohywlIWLBZo1jeGmhdpVIbCnFhxAH92cwdV41oyINc";
const SWAGGER_UI_JS_SRI: &str = "sha384-fUpRgC19yPykTqzdrUbdAg8NTiu16NEKf9U12J+IJWCg8/1mEI8f2+PEIz60Wyd+";

/// Configuration of the generated spec and docs page. Enable with
/// [`App::openapi`](crate::App::openapi).
#[derive(Clone, Debug)]
pub struct OpenApi {
    title: String,
    version: String,
    description: Option<String>,
    servers: Vec<String>,
    docs_path: String,
    spec_path: String,
    public: bool,
}

impl OpenApi {
    /// A spec titled `title`, at API version `version`.
    ///
    /// The spec and docs page are served in development and testing only;
    /// call [`public`](Self::public) to also serve them in production.
    pub fn new(title: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            version: version.into(),
            description: None,
            servers: Vec::new(),
            docs_path: "/docs".into(),
            spec_path: "/openapi.json".into(),
            public: false,
        }
    }
    /// Also serve the spec and docs page outside development and testing
    /// (they list every route of your API, so this is off by default).
    pub fn public(mut self, on: bool) -> Self {
        self.public = on;
        self
    }
    /// Whether the spec and docs page are served in the current environment.
    pub fn is_served(&self) -> bool {
        self.public || crate::config::is_local()
    }
    /// A description shown at the top of the docs (Markdown).
    pub fn description(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }
    /// Add a server URL (e.g. `https://api.example.com`).
    pub fn server(mut self, url: impl Into<String>) -> Self {
        self.servers.push(url.into());
        self
    }
    /// Where the Swagger UI page is served (default `/docs`).
    pub fn docs_path(mut self, p: impl Into<String>) -> Self {
        self.docs_path = p.into();
        self
    }
    /// Where the JSON spec is served (default `/openapi.json`).
    pub fn spec_path(mut self, p: impl Into<String>) -> Self {
        self.spec_path = p.into();
        self
    }
    /// The docs page path.
    pub fn docs_url(&self) -> &str {
        &self.docs_path
    }
    /// The spec path.
    pub fn spec_url(&self) -> &str {
        &self.spec_path
    }

    /// Build the spec for a list of `(method, path, doc)` routes.
    pub fn build<'a>(&self, routes: impl IntoIterator<Item = (Option<&'a str>, &'a str, &'a RouteDoc)>) -> Value {
        let mut components = Components::default();
        let mut paths: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
        let mut used_ids: HashMap<String, usize> = HashMap::new();
        let mut any_auth = false;

        let routes: Vec<_> = routes.into_iter().collect();
        for (i, &(method, path, doc)) in routes.iter().enumerate() {
            if doc.hidden || path == self.docs_path || path == self.spec_path {
                continue;
            }
            // A spec has room for one version at the same address: the last one.
            if doc.version_header.is_some() && routes[i + 1..].iter().any(|(m, p, d)| *m == method && *p == path && !d.hidden) {
                continue;
            }
            let methods: Vec<String> = match method {
                Some(m) if m == "HEAD" || m == "OPTIONS" => continue,
                Some(m) => vec![m.to_ascii_lowercase()],
                None => ["get", "post", "put", "patch", "delete"].iter().map(|s| s.to_string()).collect(),
            };
            any_auth |= doc.auth;
            let all = crate::route_rules::params(path).count();
            let paths_of: Vec<_> = crate::route_rules::expand(path).iter().map(|p| openapi_path(p)).collect();
            for ((oa_path, names), m) in paths_of.iter().flat_map(|p| methods.iter().map(move |m| (p, m.clone()))) {
                let mut op = operation(doc, &m, names, all, &mut components);
                if let Some(id) = &doc.operation_id {
                    let n = used_ids.entry(id.clone()).or_insert(0);
                    *n += 1;
                    let id = if *n == 1 { id.clone() } else { format!("{id}_{n}") };
                    op.insert("operationId".into(), json!(id));
                }
                paths.entry(oa_path.clone()).or_default().insert(m, Value::Object(op));
            }
        }

        let mut info = json!({ "title": self.title, "version": self.version });
        if let Some(d) = &self.description {
            info["description"] = json!(d);
        }
        let mut comps = json!({ "schemas": components.schemas, });
        if any_auth {
            comps["securitySchemes"] = json!({ "bearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" } });
        }
        if components.schemas.is_empty() {
            comps.as_object_mut().unwrap().remove("schemas");
        }
        let mut spec = json!({ "openapi": "3.1.0", "info": info, "paths": paths, "components": comps });
        if !self.servers.is_empty() {
            spec["servers"] = self.servers.iter().map(|u| json!({ "url": u })).collect();
        }
        spec
    }

    /// The Swagger UI page.
    pub fn docs_html(&self) -> String {
        let title = html_escape(&self.title);
        let spec = crate::dev_page::script_json(&self.spec_path);
        format!(
            r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} · API docs</title>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@{SWAGGER_UI_VERSION}/swagger-ui.css" integrity="{SWAGGER_UI_CSS_SRI}" crossorigin="anonymous">
<style>body{{margin:0}} .swagger-ui .topbar{{display:none}}</style>
</head>
<body>
<div id="swagger-ui"></div>
<script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@{SWAGGER_UI_VERSION}/swagger-ui-bundle.js" integrity="{SWAGGER_UI_JS_SRI}" crossorigin="anonymous"></script>
<script>
window.ui = SwaggerUIBundle({{ url: {spec}, dom_id: "#swagger-ui", deepLinking: true, persistAuthorization: true, tryItOutEnabled: true }});
</script>
</body>
</html>"##
        )
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The schema without `null`: a parameter that is in the path has a value.
fn not_null(mut schema: Value) -> Value {
    if let Some([one, null]) = schema["type"].as_array().map(Vec::as_slice) {
        if null == "null" {
            schema["type"] = one.clone();
        }
    }
    schema
}

/// `/users/{id}/{*rest}` → (`/users/{id}/{rest}`, `["id", "rest"]`).
fn openapi_path(path: &str) -> (String, Vec<String>) {
    let mut names = Vec::new();
    let p = path
        .split('/')
        .map(|seg| match seg.strip_prefix("{*").or_else(|| seg.strip_prefix('{')).and_then(|s| s.strip_suffix('}')) {
            Some(n) => {
                names.push(n.to_string());
                format!("{{{n}}}")
            }
            None => seg.to_string(),
        })
        .collect::<Vec<_>>()
        .join("/");
    (p, names)
}

/// `all` is how many parameters the path has with the optional ones.
fn operation(doc: &RouteDoc, method: &str, path_names: &[String], all: usize, c: &mut Components) -> Map<String, Value> {
    let mut op = Map::new();
    if let Some(s) = &doc.summary {
        op.insert("summary".into(), json!(s));
    }
    if let Some(d) = &doc.description {
        op.insert("description".into(), json!(d));
    }
    if !doc.tags.is_empty() {
        op.insert("tags".into(), json!(doc.tags));
    }
    if doc.deprecated {
        op.insert("deprecated".into(), json!(true));
    }

    let mut params = Vec::new();
    if let Some((header, version, required)) = &doc.version_header {
        params.push(json!({ "name": header, "in": "header", "required": required, "schema": { "type": "string", "enum": [version] } }));
    }
    let typed = doc.path_params.len() == all;
    for (i, name) in path_names.iter().enumerate() {
        let mut schema = if typed { not_null((doc.path_params[i])(c)) } else { json!({ "type": "string" }) };
        // A type such as `i64` already says more than the rule.
        if schema["type"] == "string" {
            if let Some(rule) = doc.param_rules.iter().find(|(n, _)| n == name).and_then(|(_, rule)| rule.as_object()) {
                schema.as_object_mut().into_iter().for_each(|s| s.extend(rule.clone()));
            }
        }
        params.push(json!({ "name": name, "in": "path", "required": true, "schema": schema }));
    }
    if let Some(q) = doc.query {
        let schema = q(c);
        let resolved = c.resolve(&schema).clone();
        let required: Vec<&str> =
            resolved.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        if let Some(props) = resolved.get("properties").and_then(Value::as_object) {
            for (name, s) in props {
                let mut p = json!({ "name": name, "in": "query", "required": required.contains(&name.as_str()), "schema": s });
                if let Some(d) = s.get("description") {
                    p["description"] = d.clone();
                }
                params.push(p);
            }
        }
    }
    if !params.is_empty() {
        op.insert("parameters".into(), Value::Array(params));
    }

    if let Some((ct, schema)) = doc.body {
        let schema = match (ct, schema) {
            (_, Some(f)) => f(c),
            ("multipart/form-data", None) => json!({ "type": "object", "additionalProperties": { "type": "string", "format": "binary" } }),
            _ => json!({}),
        };
        op.insert("requestBody".into(), json!({ "required": true, "content": { ct: { "schema": schema } } }));
    }

    let mut responses = Map::new();
    let (status, ct, schema) = doc.response.unwrap_or((if method == "post" && doc.body.is_some() { 201 } else { 200 }, "", None));
    let mut ok = json!({ "description": status_text(status) });
    if status != 204 && !ct.is_empty() {
        let schema = schema.map(|f| f(c)).unwrap_or_else(|| json!({}));
        ok["content"] = json!({ ct: { "schema": schema } });
    }
    responses.insert(status.to_string(), ok);
    if doc.auth {
        responses.insert("401".into(), error_response(c, "Not logged in, or the token is invalid."));
        op.insert("security".into(), json!([{ "bearerAuth": [] }]));
    }
    if !path_names.is_empty() {
        responses.insert("404".into(), error_response(c, "Not found."));
    }
    if doc.validated {
        let schema = c.named("ValidationError", |_| {
            json!({
                "type": "object",
                "description": "The input did not pass validation: one list of messages per field.",
                "properties": {
                    "error": { "type": "object", "properties": {
                        "status": { "type": "integer" }, "code": { "type": "string" }, "message": { "type": "string" },
                        "details": { "type": "object", "properties": {
                            "fields": { "type": "object", "additionalProperties": { "type": "array", "items": { "type": "string" } } }
                        } }
                    } }
                }
            })
        });
        responses.insert(
            "422".into(),
            json!({ "description": "Validation failed.", "content": { "application/json": { "schema": schema } } }),
        );
    }
    op.insert("responses".into(), Value::Object(responses));
    op
}

fn error_response(c: &mut Components, description: &str) -> Value {
    let schema = c.named("Error", |_| {
        json!({
            "type": "object",
            "properties": { "error": { "type": "object", "properties": {
                "status": { "type": "integer" }, "code": { "type": "string" }, "message": { "type": "string" }
            } } }
        })
    });
    json!({ "description": description, "content": { "application/json": { "schema": schema } } })
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        _ => "Success",
    }
}

/// How a handler argument shows up in the API docs, for types taken directly
/// as arguments: `#[derive(Validate)]` input types (query or body),
/// `#[model]` types (a path parameter) and `Auth` (login required).
pub trait DescribeArg {
    /// Add this argument to a route's docs; `method` is `GET`, `POST`, ...
    fn describe_arg(doc: RouteDoc, method: &str) -> RouteDoc;
}

#[doc(hidden)]
pub mod __private {
    //! Used by the macros: the schema of `T` when it implements [`ToSchema`],
    //! "any JSON" otherwise, and argument docs when `T` implements
    //! [`DescribeArg`] (autoref specialization).
    use super::{Components, DescribeArg, RouteDoc, SchemaFn, ToSchema, Value};
    use std::marker::PhantomData;

    pub struct ArgProbe<T: ?Sized>(pub PhantomData<T>);

    pub trait ViaDescribeArg {
        fn chy_arg(&self, d: RouteDoc, method: &str) -> RouteDoc;
    }
    impl<T: DescribeArg + ?Sized> ViaDescribeArg for &ArgProbe<T> {
        fn chy_arg(&self, d: RouteDoc, method: &str) -> RouteDoc {
            T::describe_arg(d, method)
        }
    }

    pub trait ViaNoArgDoc {
        fn chy_arg(&self, d: RouteDoc, method: &str) -> RouteDoc;
    }
    impl<T: ?Sized> ViaNoArgDoc for ArgProbe<T> {
        fn chy_arg(&self, d: RouteDoc, _: &str) -> RouteDoc {
            d
        }
    }

    pub struct ResponseProbe<T: ?Sized>(pub PhantomData<T>);

    /// The JSON schema of a response type, when it has one.
    pub trait ViaResponseSchema {
        fn chy_response(&self) -> Option<SchemaFn>;
    }
    impl<T: ToSchema> ViaResponseSchema for &ResponseProbe<T> {
        fn chy_response(&self) -> Option<SchemaFn> {
            Some(T::schema)
        }
    }

    pub trait ViaNoResponseSchema {
        fn chy_response(&self) -> Option<SchemaFn>;
    }
    impl<T: ?Sized> ViaNoResponseSchema for ResponseProbe<T> {
        fn chy_response(&self) -> Option<SchemaFn> {
            None
        }
    }

    pub struct Probe<T: ?Sized>(pub PhantomData<T>);

    pub trait ViaToSchema {
        fn chy_schema(&self, c: &mut Components) -> Value;
    }
    impl<T: ToSchema + ?Sized> ViaToSchema for &Probe<T> {
        fn chy_schema(&self, c: &mut Components) -> Value {
            T::schema(c)
        }
    }

    pub trait ViaFallback {
        fn chy_schema(&self, c: &mut Components) -> Value;
    }
    impl<T: ?Sized> ViaFallback for Probe<T> {
        fn chy_schema(&self, _: &mut Components) -> Value {
            serde_json::json!({})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_from_docs() {
        let doc = RouteDoc::default()
            .summary("Show a user")
            .tag("Users")
            .path_param(i64::schema)
            .json_response(200, Vec::<String>::schema)
            .auth();
        let hidden = RouteDoc::default().hidden();
        let spec = OpenApi::new("T", "1").build([(Some("GET"), "/users/{id}", &doc), (Some("GET"), "/secret", &hidden)]);
        let op = &spec["paths"]["/users/{id}"]["get"];
        assert_eq!(op["summary"], "Show a user");
        assert_eq!(op["parameters"][0]["schema"]["type"], "integer");
        assert_eq!(op["responses"]["200"]["content"]["application/json"]["schema"]["type"], "array");
        assert!(op["responses"]["401"].is_object());
        assert!(spec["components"]["securitySchemes"]["bearerAuth"].is_object());
        assert!(spec["paths"].get("/secret").is_none());
    }

    #[test]
    fn constraints_follow_the_type() {
        assert_eq!(constrain(json!({"type": "string"}), Some(2.0), None)["minLength"], 2);
        assert_eq!(constrain(json!({"type": ["integer", "null"]}), None, Some(9.0))["maximum"], 9);
        assert_eq!(constrain(json!({"type": "array"}), None, Some(3.0))["maxItems"], 3);
        assert_eq!(nullable(json!({"$ref": "#/x"}))["anyOf"][1]["type"], "null");
    }
}
