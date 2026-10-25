use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct ExpandRequest {
    pub anchor_id: Option<String>,
    pub topic: Option<String>,
    pub year: Option<String>,
    #[serde(default)]
    pub replace: bool,
}

#[derive(Serialize)]
pub struct ExpandSummary {
    pub events_added: u64,
    pub links_added: u64,
    pub links_already_present: u64,
    pub items_rejected: u64,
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
