use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Political,
    Economic,
    Demographic,
    Environmental,
}

impl Category {
    pub const ALL: [Category; 4] = [
        Category::Political,
        Category::Economic,
        Category::Demographic,
        Category::Environmental,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Political => "Political",
            Category::Economic => "Economic",
            Category::Demographic => "Demographic",
            Category::Environmental => "Environmental",
        }
    }
}

impl FromStr for Category {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Political" => Ok(Category::Political),
            "Economic" => Ok(Category::Economic),
            "Demographic" => Ok(Category::Demographic),
            "Environmental" => Ok(Category::Environmental),
            other => Err(format!("unknown category '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventNode {
    pub id: String,
    pub title: String,
    pub year: i32,
    pub category: Category,
    pub context: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkType {
    DirectCause,
    Catalyst,
    Disruption,
}

impl LinkType {
    pub const ALL: [LinkType; 3] = [
        LinkType::DirectCause,
        LinkType::Catalyst,
        LinkType::Disruption,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LinkType::DirectCause => "DirectCause",
            LinkType::Catalyst => "Catalyst",
            LinkType::Disruption => "Disruption",
        }
    }
}

impl FromStr for LinkType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "DirectCause" => Ok(LinkType::DirectCause),
            "Catalyst" => Ok(LinkType::Catalyst),
            "Disruption" => Ok(LinkType::Disruption),
            other => Err(format!("unknown link type '{other}'")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CausalEdge {
    pub link_type: LinkType,
    pub description: String,
    pub weight: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_round_trips_through_text() {
        for c in Category::ALL {
            assert_eq!(c.as_str().parse::<Category>().unwrap(), c);
        }
    }

    #[test]
    fn link_type_round_trips_through_text() {
        for t in LinkType::ALL {
            assert_eq!(t.as_str().parse::<LinkType>().unwrap(), t);
        }
    }

    #[test]
    fn unknown_values_are_errors_not_defaults() {
        assert!("Cultural".parse::<Category>().is_err());
        assert!("Whatever".parse::<LinkType>().is_err());
    }
}
