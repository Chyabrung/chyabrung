use chyabrung::prelude::*;

/// `POST /api/posts` and `PUT /api/posts/:id`
#[derive(Debug, Deserialize, Serialize, Validate)]
pub struct PostRequest {
    #[validate(required, min = 3, max = 200)]
    pub title: String,
    #[validate(required)]
    pub body: String,
    #[serde(default)]
    pub published: bool,
}

/// `?page=2&per_page=20` on list endpoints.
#[derive(Debug, Deserialize, Validate)]
pub struct PageQuery {
    #[validate(min = 1)]
    pub page: Option<u64>,
    #[validate(min = 1, max = 100)]
    pub per_page: Option<u64>,
}
