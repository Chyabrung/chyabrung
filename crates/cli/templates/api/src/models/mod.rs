//! # Models: one Rust struct per database table
//!
//! A model describes the columns of a table and lets you query it:
//! `User::find(&db, 1)`, `Post::query(&db).where_("published", true).get()`,
//! `post.save(&db)`, `post.delete(&db)`.
//!
//! - Create a new one with `chy make:model Comment -m` (`-m` also creates its
//!   migration in `migrations/`). The model is added to this file for you.
//! - The table itself is created by a migration, not by the model.
//! - Keep request handling out of here: that belongs in `controllers/`.

pub mod post;
pub mod user;

pub use post::Post;
pub use user::User;
