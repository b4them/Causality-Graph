use std::collections::{HashMap, HashSet, VecDeque};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::Direction;
use petgraph::visit::EdgeRef;
use petgraph::algo::{tarjan_scc, astar};
use crate::events::{EventNode, CausalEdge};
use serde::{Deserialize, Serialize};
use std::fs;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct EventChainGraph {
    graph: DiGraph<Rc<EventNode>, CausalEdge>,
    id_map: HashMap<String, NodeIndex>,
}

#[derive(Serialize, Deserialize)]
pub struct GraphFixture {
    pub events: Vec<EventNode>,
    pub links: Vec<LinkFixture>,
}

#[derive(Serialize, Deserialize)]
pub struct LinkFixture {
    pub from: String,
    pub to: String,
    pub edge: CausalEdge,
}

#[derive(Serialize)]
struct D3Link{
    source: String,
    target: String,
    edge: CausalEdge,
}

#[derive(Serialize)]
struct D3Graph{
    nodes: Vec<Rc<EventNode>>,
    links: Vec<D3Link>,
}

impl EventChainGraph {

    pub fn new() -> Self {
        Self {
            graph: DiGraph::new(),
            id_map: HashMap::new(),
        }
    }

    pub fn add_event(&mut self, event: Rc<EventNode>) -> Result<NodeIndex, String> {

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
            .map(|rc| rc.as_ref())
    }

    pub fn get_downstream_events(&self, from_id: &str) -> Result<Vec<(&EventNode, &CausalEdge)>, String> {

        let index = self.id_map.get(from_id)
            .ok_or_else(|| format!("Event '{}' not found.", from_id))?;

        let consequences = self.graph
            .edges_directed(*index, Direction::Outgoing)
            .filter_map(|edge_ref| {
                let target_node = self.graph.node_weight(edge_ref.target())?;
                let edge_data = edge_ref.weight();
                Some((target_node.as_ref(), edge_data))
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
                    cascade.push((node.as_ref(), depth));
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
            graph.add_event(Rc::new(event))?;
        }

        for link in fixture.links {
            graph.add_link(&link.from, &link.to, link.edge)?;
        }
        Ok(graph)
    }

    pub fn detect_loop(&self) -> Vec<Vec<&EventNode>> {

        let scc = tarjan_scc(&self.graph);

        let mut loops = Vec::new();

        for component in scc {
            if component.len() > 1 {
                let loop_nodes: Vec<&EventNode> = component
                    .into_iter()
                    .filter_map(|idx| self.graph.node_weight(idx))
                    .map(|rc| rc.as_ref())
                    .collect();

                loops.push(loop_nodes);
            }
        }
        loops
    }

    pub fn prune_year(&self, start_year: i32, end_year: i32) -> Self {

        let mut pruned = EventChainGraph::new();

        for node in self.graph.node_weights() {
            if node.year >= start_year && node.year <= end_year {
                let _ = pruned.add_event(Rc::clone(node));
            }
        }

        for edge in self.graph.edge_references() {
            if let (Some(source_node), Some(target_node)) = (
                self.graph.node_weight(edge.source()),
                self.graph.node_weight(edge.target())
            ) {
                if pruned.id_map.contains_key(&source_node.id) &&
                    pruned.id_map.contains_key(&target_node.id)
                {
                    let _ = pruned.add_link(
                        &source_node.id,
                        &target_node.id,
                        edge.weight().clone()
                    );
                }
            }
        }
        pruned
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
            self.add_event(Rc::new(event)).map_err(|e| JsError::new(&e))?;
        }
        for link in fixture.links {
            let _ = self.add_link(&link.from, &link.to, link.edge);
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

    #[wasm_bindgen]
    pub fn get_loops_wasm(&self) -> Result<JsValue, JsError> {
    
        let loops = self.detect_loop();

        let js_array = serde_wasm_bindgen::to_value(&loops)
            .map_err(|e| JsError::new(&e.to_string()))?;
        Ok(js_array)
    }

    #[wasm_bindgen]
    pub fn prune_year_wasm(&self, start_year: i32, end_year: i32) -> EventChainGraph {
        self.prune_year(start_year, end_year)
    }

    #[wasm_bindgen]
    pub fn export_for_d3(&self) -> Result<JsValue, JsError> {
        let mut nodes = Vec::new();
        let mut links = Vec::new();

        for node in self.graph.node_weights() {
            nodes.push(Rc::clone(node));
        }
        for edge in self.graph.edge_references() {
            if let (Some(source_node), Some(target_node)) = (
                self.graph.node_weight(edge.source()),
                self.graph.node_weight(edge.target())
        ) {
                links.push(D3Link {
                    source: source_node.id.clone(),
                    target: target_node.id.clone(),
                    edge: edge.weight().clone(),
                });
            }
        }
        let d3_data = D3Graph { nodes, links};

        serde_wasm_bindgen::to_value(&d3_data)
            .map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn shortest_path_wasm(&self, from_id: &str, to_id: &str) -> Result<JsValue, JsError> {
        let start_idx = self.id_map.get(from_id)
            .ok_or_else(|| JsError::new("Start ID not found"))?;
        let end_idx = self.id_map.get(to_id)
            .ok_or_else(|| JsError::new("End ID not found"))?;

        let path = astar(
            &self.graph,
            *start_idx,
            |finish| finish == *end_idx,
            |_| 1.0,
            |_| 0.0,
        );

        match path {
            Some((_cost, node_indices)) => {
                let path_ids: Vec<String> = node_indices.into_iter()
                    .filter_map(|idx| self.graph.node_weight(idx))
                    .map(|node| node.id.clone())
                    .collect();

                serde_wasm_bindgen::to_value(&path_ids).map_err(|e| JsError::new(&e.to_string()))
            },
            None => {
                serde_wasm_bindgen::to_value(&Vec::<String>::new()).map_err(|e| JsError::new(&e.to_string()))
            }
        }
    }
}
