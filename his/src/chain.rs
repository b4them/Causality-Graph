use std::collections::HashMap;
use petgraph::graph::{DiGraph, NodeIndex};
use crate::events::{{EventNode, CasualEdge}};

pub struct EventChainGraph {

    graph: DiGraph<EventNode, CasualEdge>,

    id_map: HashMap<String, NodeIndex>,
}

impl EventChainGraph {

    pub fn new() -> Self {
        Self {
            graph: DiGraph::new(),
            id_map: HashMap::new(),
        }
    }

    pub fn add_event(&mut self, event: EventNode) -> Result<NodeIndex, String> {

        let id = event.id.clone();

        if self.id_map.contains_key(&id) {
            return Err(format!("Node with ID '{}' already exists.", id));
        }

        let index = self.graph.add_node(event);

        self.id_map.insert(id, index);

        Ok(index)
    }

    pub fn add_link(&mut self, from_id: &str, to_id: &str, edge: CasualEdge) -> Result<(), String> {

        let from_index = self.id_map.get(from_id)
            .ok_or_else(|| format!("Source ID '{}' not found.", from_id))?;

        let to_index = self.id_map.get(to_id)
            .ok_or_else(|| format!("Target ID '{}' not found.", to_id))?;

        self.graph.add_edge(*from_index, *to_index, edge);

        Ok(())
    }
}
