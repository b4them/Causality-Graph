use serde::{Serialize, Deserialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventNode {
    pub id: String,
    pub title: String,
    pub year: i32,
    pub category: String,
    pub context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum LinkType {
    DirectCause,
    Catalyst,
    Disruption,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalEdge {
    pub link_type: LinkType,
    pub description: String,
    pub weight: f32,
}
