use std::collections::{HashMap, HashSet, VecDeque};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::Direction;
use petgraph::visit::EdgeRef;
use crate::events::{EventNode, CausalEdge};
use serde::Deserialize;
use std::fs;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct EventChainGraph {

    graph: DiGraph<EventNode, CausalEdge>,
    id_map: HashMap<String, NodeIndex>,
}

#[derive(Deserialize)]
struct GraphFixture {
    events: Vec<EventNode>,
    links: Vec<LinkFixture>,
}

#[derive(Deserialize)]
struct LinkFixture {
    from: String,
    to: String,
    edge: CausalEdge,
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

    pub fn add_link(&mut self, from_id: &str, to_id: &str, edge: CausalEdge) -> Result<(), String> {

        let from_index = self.id_map.get(from_id)
            .ok_or_else(|| format!("Source ID '{}' not found.", from_id))?;

        let to_index = self.id_map.get(to_id)
            .ok_or_else(|| format!("Target ID '{}' not found.", to_id))?;

        self.graph.add_edge(*from_index, *to_index, edge);

        Ok(())
    }

    pub fn get_event(&self, id: &str) -> Option<&EventNode> {

        self.id_map
            .get(id)
            .and_then(|&idx| self.graph.node_weight(idx))
    }

    pub fn get_downstream_events(&self, from_id: &str) -> Result<Vec<(&EventNode, &CausalEdge)>, String> {

        let index = self.id_map.get(from_id)
            .ok_or_else(|| format!("Event '{}' not found.", from_id))?;

        let consequences = self.graph
            .edges_directed(*index, Direction::Outgoing)
            .filter_map(|edge_ref| {
                let target_node = self.graph.node_weight(edge_ref.target())?;
                let edge_data = edge_ref.weight();
                Some((target_node, edge_data))
            })
            .collect();
        Ok(consequences)
    }

    pub fn get_ripple_effects(&self, start_id: &str) -> Result<Vec<(&EventNode, usize)>, String> {
        let start_index = self.id_map.get(start_id)
            .ok_or_else(|| format!("Event '{}' not found.", start_id))?;

        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        let mut cascade = Vec::new();

        queue.push_back((*start_index, 0));
        visited.insert(*start_index);

        while let Some((current_idx, depth)) = queue.pop_front() {
            if depth > 0 {
                if let Some(node) = self.graph.node_weight(current_idx) {
                    cascade.push((node, depth));
                }
            }

            for edge in self.graph.edges_directed(current_idx, Direction::Outgoing) {
                let next_idx = edge.target();

                if visited.insert(next_idx) {
                    queue.push_back((next_idx, depth + 1));
                }
            }
        }
        Ok(cascade)
    }

    pub fn from_json_file(file_path: &str) -> Result<Self, String> {
        let mut graph = EventChainGraph::new();

        let file_contents = fs::read_to_string(file_path)
            .map_err(|e| format!("Failed to read file '{}': {}", file_path, e))?;

        let fixture: GraphFixture = serde_json::from_str(&file_contents)
            .map_err(|e| format!("Failed to parse JSON: {}", e))?;

        for event in fixture.events {
            graph.add_event(event)?;
        }

        for link in fixture.links {
            graph.add_link(&link.from, &link.to, link.edge)?;
        }
        Ok(graph)
    }
}

#[wasm_bindgen]
impl EventChainGraph {

    #[wasm_bindgen(constructor)]
    pub fn new_wasm() -> Self {
        EventChainGraph::new()
    }

    #[wasm_bindgen]
    pub fn load_from_str(&mut self, json_str: &str) -> Result<(), JsError> {

        let fixture: GraphFixture = serde_json::from_str(json_str)
            .map_err(|e| JsError::new(&format!("JSON Parse Error: {}", e)))?;

        for event in fixture.events {
            self.add_event(event).map_err(|e| JsError::new(&e))?;
        }
        for link in fixture.links {
            self.add_link(&link.from, &link.to, link.edge).map_err(|e| JsError::new(&e))?;
        }
        Ok(())
    }

    #[wasm_bindgen]
    pub fn query_ripple_effects_wasm(&self, start_id: &str) -> Result<JsValue, JsError> {
        let cascade = self.get_ripple_effects(start_id)
            .map_err(|e| JsError::new(&e))?;
        let js_array = serde_wasm_bindgen::to_value(&cascade)
            .map_err(|e| JsError::new(&e.to_string()))?;

        Ok(js_array)
    }
}
