use serde::{Serialize, Deserialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EventCategory {

    Environmental {
        disaster_type: String,
        duration_years: u32
    },

    Demographic {
        shift_volume: u32,
        cause: String,
        change_type: String,
    },

    Political {
        political_situation: String
    },

    Economic {
        severity_index: f32,
        affected_trade_route: String
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventNode {
    pub id: String,
    pub title: String,
    pub year: i32,
    pub category: EventCategory,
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
