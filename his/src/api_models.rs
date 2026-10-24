use serde::{Deserialize};

#[derive(Deserialize)]
pub struct ExpandRequest {
    pub topic: String,
    pub year: Option<String>,
}

#[derive(Deserialize)]
pub struct WikiResponse {
    pub query: WikiQuery,
}

#[derive(Deserialize)]
pub struct WikiQuery {
    pub pages: Vec<WikiPage>,
}

#[derive(Deserialize)]
pub struct WikiPage {
    pub title: String,
    #[serde(default)]
    pub extract: String,
}

#[derive(Deserialize)]
pub struct WikiSearchResponse {
    pub query: WikiSearchQuery,
}

#[derive(Deserialize)]
pub struct WikiSearchQuery {
    pub search: Vec<WikiSearchResult>,
}

#[derive(Deserialize)]
pub struct WikiSearchResult {
    pub title: String,
}

#[derive(Deserialize)]
pub struct OllamaResponse {
    pub response: String,
}
