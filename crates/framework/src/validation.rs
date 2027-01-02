//! Validation: the `Validate` trait, rules and (with `macros`) the derive.

pub use chyabrung_core::validation::*;
#[cfg(feature = "macros")]
pub use chyabrung_macros::Validate;

use chyabrung_core::{Error, PathParams, Request, Result};
use serde::de::DeserializeOwned;
use std::future::Future;
use std::pin::Pin;

/// Read and check the input of a request (used by `#[derive(Validate)]`).
#[doc(hidden)]
pub async fn read_input<T: chyabrung_core::Validate + DeserializeOwned + Send>(req: Request) -> Result<T> {
    let who = Who::of(req.extensions());
    chyabrung_core::validation::read_input(req, |rules| check_database(rules, who)).await
}

/// Check every rule of a value you made yourself, also those that ask the database.
/// Handler arguments are already checked.
///
/// ```ignore
/// validation::check(&input).await?;
/// ```
///
/// `ignore(route)`, `ignore(auth)` and `current_password` need a request, so they
/// don't work here.
pub fn check<T: chyabrung_core::Validate>(input: &T) -> impl Future<Output = Result<()>> + Send + 'static {
    let (errors, rules) = check_all(input);
    // Boxed so the future does not borrow `input`.
    let work: Pin<Box<dyn Future<Output = Result<()>> + Send>> = Box::pin(finish(errors, rules, |rules| check_database(rules, Who::default())));
    work
}

/// What `ignore(route)`, `ignore(auth)` and `current_password` read from the request.
#[derive(Default)]
#[cfg_attr(not(feature = "db"), allow(dead_code))]
struct Who {
    params: Option<PathParams>,
    user: Option<String>,
}

impl Who {
    fn of(extensions: &http::Extensions) -> Self {
        #[cfg(feature = "auth")]
        let user = extensions.get::<chyabrung_auth::Identity>().map(|i| i.id.clone());
        #[cfg(not(feature = "auth"))]
        let user = None;
        Self { params: extensions.get::<PathParams>().cloned(), user }
    }

    /// The `id` of the row to leave out.
    #[cfg(feature = "db")]
    fn row(&self, ignore: &Ignore, table: &str) -> Result<Option<String>> {
        let Ignore::Route(name) = ignore else { return Ok(self.user.clone()) };
        let own = chyabrung_core::str::Str::singular(table);
        let name = name.unwrap_or(&own);
        let params = self.params.as_ref();
        params.and_then(|p| p.get(name).or_else(|| p.get("id"))).map(|v| Some(v.to_string())).ok_or_else(|| {
            Error::internal(format!("`ignore(route)` found no `{{{name}}}` or `{{id}}` in the URL of this route: name the parameter, like `ignore(route(\"user\"))`"))
        })
    }
}

#[cfg(not(feature = "db"))]
async fn check_database(_: Vec<DatabaseRule>, _: Who) -> Result<ValidationErrors> {
    Err(Error::internal("The rules `unique`, `exists` and `current_password` need a database: run `chy add postgres` (or mysql / sqlite)"))
}

#[cfg(feature = "db")]
async fn check_database(rules: Vec<DatabaseRule>, who: Who) -> Result<ValidationErrors> {
    let mut errors = ValidationErrors::new();
    if rules.iter().all(|r| r.values.is_empty()) {
        return Ok(errors);
    }
    let db = chyabrung_db::Db::current()?;
    for rule in rules.into_iter().filter(|r| !r.values.is_empty()) {
        let passes = match &rule.kind {
            DatabaseRuleKind::Exists => all_exist(&db, &rule).await?,
            DatabaseRuleKind::Unique { ignore, ignore_case } => {
                let row = match ignore {
                    Some(ignore) => who.row(ignore, rule.table)?,
                    None => None,
                };
                !taken(&db, &rule, row, *ignore_case).await?
            }
            DatabaseRuleKind::CurrentPassword => is_password(&db, &rule, who.user.as_deref()).await?,
        };
        if !passes {
            errors.add(rule.field.clone(), rule.failed());
        }
    }
    Ok(errors)
}

#[cfg(feature = "db")]
async fn all_exist(db: &chyabrung_db::Db, rule: &DatabaseRule) -> Result<bool> {
    let mut values = rule.values.clone();
    values.sort_by_key(|v| v.to_string());
    values.dedup();
    let wanted = values.len();
    let found = db.tenant_table(rule.table).await?.select(&[rule.column]).distinct().where_in(rule.column, values).get_json().await?;
    Ok(found.len() >= wanted)
}

#[cfg(feature = "db")]
async fn taken(db: &chyabrung_db::Db, rule: &DatabaseRule, row: Option<String>, ignore_case: bool) -> Result<bool> {
    let mut query = db.tenant_table(rule.table).await?;
    if ignore_case {
        let column = db.dialect().quote_ident(rule.column);
        let marks = vec!["lower(?)"; rule.values.len()].join(", ");
        query = query.where_raw(&format!("lower({column}) in ({marks})"), rule.values.iter().cloned().map(Into::into));
    } else {
        query = query.where_in(rule.column, rule.values.clone());
    }
    if let Some(id) = row {
        query = query.where_raw(&format!("{} <> ?", id_as_text(db)), [id.to_lowercase().into()]);
    }
    query.exists().await
}

/// The `id` column as text, because an id from the URL or the session is text
/// and the column can be a number.
#[cfg(feature = "db")]
fn id_as_text(db: &chyabrung_db::Db) -> String {
    let text = if db.dialect() == chyabrung_db::Dialect::MySql { "char" } else { "text" };
    format!("lower(cast({} as {text}))", db.dialect().quote_ident("id"))
}

#[cfg(all(feature = "db", feature = "auth"))]
async fn is_password(db: &chyabrung_db::Db, rule: &DatabaseRule, user: Option<&str>) -> Result<bool> {
    let (Some(user), Some(password)) = (user, rule.values.first().and_then(|v| v.as_str())) else { return Ok(false) };
    let query = db.table(rule.table).select(&[rule.column]);
    let row = query.where_raw(&format!("{} = ?", id_as_text(db)), [user.to_lowercase().into()]).limit(1).get_json().await?;
    let hash = row.first().and_then(|r| r.get(rule.column)).and_then(|v| v.as_str()).map(str::to_owned);
    Ok(chyabrung_auth::password::check_async(password.to_owned(), hash).await)
}

#[cfg(all(feature = "db", not(feature = "auth")))]
async fn is_password(_: &chyabrung_db::Db, _: &DatabaseRule, _: Option<&str>) -> Result<bool> {
    Err(Error::internal("The rule `current_password` needs logins: run `chy add auth`"))
}
