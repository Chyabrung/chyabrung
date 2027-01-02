//! Rows of one tenant, in tables that several tenants share.

use crate::query::QueryBuilder;

/// The column that says whose row it is.
pub const COLUMN: &str = "tenant_id";

/// The tenant whose rows a table with these columns may show right now, or
/// `None` for all rows: outside a tenant, or when it has its own database.
pub(crate) fn of(columns: &[&str]) -> Option<String> {
    chyabrung_core::tenant::current().filter(|t| !t.own_database && columns.contains(&COLUMN)).map(|t| t.id)
}

/// Keep a query on a table with these columns to the current tenant.
pub(crate) fn scope(query: QueryBuilder, columns: &[&str]) -> QueryBuilder {
    match of(columns) {
        Some(id) => query.scoped_to(COLUMN, id),
        None => query,
    }
}
