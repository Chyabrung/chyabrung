//! The dates of this crate as GraphQL scalars. Only the crate of a type may
//! do this; the rest of GraphQL is in `chyabrung-graphql`.

macro_rules! scalars {
    ($($ty:ty, $name:literal, $about:literal;)*) => {
        $(async_graphql::scalar!($ty, $name, $about);)*
    };
}

use crate::time::{BsDate, Date, Timestamp};

scalars! {
    Timestamp, "Timestamp", "A moment, like `2026-05-01T10:00:00Z`";
    Date, "Date", "A day, like `2026-05-01`";
    BsDate, "BsDate", "A day in Bikram Sambat, like `2083-01-18`";
}
