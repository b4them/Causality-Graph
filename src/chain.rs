use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use petgraph::Direction;
use petgraph::algo::{astar, tarjan_scc};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

use crate::events::{CausalEdge, EventNode};

#[wasm_bindgen]
#[derive(Default)]
pub struct EventChainGraph {
    graph: DiGraph<Rc<EventNode>, CausalEdge>,
    id_map: HashMap<String, NodeIndex>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GraphFixture {
    pub events: Vec<EventNode>,
    pub links: Vec<LinkFixture>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct LinkFixture {
    pub from: String,
    pub to: String,
    pub edge: CausalEdge,
}

#[derive(Serialize)]
struct D3Link {
    source: String,
    target: String,
    edge: CausalEdge,
}

#[derive(Serialize)]
struct D3Graph {
    nodes: Vec<Rc<EventNode>>,
    links: Vec<D3Link>,
}

#[derive(Serialize)]
struct PathResult {
    path: Vec<String>,
    strength: f64,
}

const MIN_WEIGHT: f64 = 0.01;

impl EventChainGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_fixture(fixture: GraphFixture) -> Result<Self, String> {
        let mut graph = Self::new();
        for event in fixture.events {
            graph.add_event(Rc::new(event))?;
        }
        for link in fixture.links {
            graph.add_link(&link.from, &link.to, link.edge)?;
        }
        Ok(graph)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_json_file(file_path: &str) -> Result<Self, String> {
        let file_contents = std::fs::read_to_string(file_path)
            .map_err(|e| format!("Failed to read file '{file_path}': {e}"))?;

        let fixture: GraphFixture = serde_json::from_str(&file_contents)
            .map_err(|e| format!("Failed to parse JSON: {e}"))?;

        Self::from_fixture(fixture)
    }

    pub fn add_event(&mut self, event: Rc<EventNode>) -> Result<NodeIndex, String> {
        if self.id_map.contains_key(&event.id) {
            return Err(format!("Node with ID '{}' already exists.", event.id));
        }

        let id = event.id.clone();
        let index = self.graph.add_node(event);
        self.id_map.insert(id, index);

        Ok(index)
    }

    pub fn add_link(&mut self, from_id: &str, to_id: &str, edge: CausalEdge) -> Result<(), String> {
        let from_index = self.index_of(from_id)?;
        let to_index = self.index_of(to_id)?;

        if from_index == to_index {
            return Err(format!("Event '{from_id}' cannot cause itself."));
        }

        self.graph.add_edge(from_index, to_index, edge);

        Ok(())
    }

    fn index_of(&self, id: &str) -> Result<NodeIndex, String> {
        self.id_map
            .get(id)
            .copied()
            .ok_or_else(|| format!("Event '{id}' not found."))
    }

    pub fn get_event(&self, id: &str) -> Option<&EventNode> {
        self.id_map
            .get(id)
            .and_then(|&idx| self.graph.node_weight(idx))
            .map(|rc| rc.as_ref())
    }

    pub fn get_downstream_events(
        &self,
        from_id: &str,
    ) -> Result<Vec<(&EventNode, &CausalEdge)>, String> {
        let index = self.index_of(from_id)?;

        let consequences = self
            .graph
            .edges_directed(index, Direction::Outgoing)
            .filter_map(|edge_ref| {
                let target_node = self.graph.node_weight(edge_ref.target())?;
                Some((target_node.as_ref(), edge_ref.weight()))
            })
            .collect();

        Ok(consequences)
    }

    pub fn get_ripple_effects(&self, start_id: &str) -> Result<Vec<(&EventNode, usize)>, String> {
        self.reachable(start_id, Direction::Outgoing)
    }

    pub fn get_root_causes(&self, start_id: &str) -> Result<Vec<(&EventNode, usize)>, String> {
        self.reachable(start_id, Direction::Incoming)
    }

    fn reachable(
        &self,
        start_id: &str,
        direction: Direction,
    ) -> Result<Vec<(&EventNode, usize)>, String> {
        let start_index = self.index_of(start_id)?;

        let mut queue = VecDeque::new();
        let mut visited = HashSet::new();
        let mut cascade = Vec::new();

        queue.push_back((start_index, 0));
        visited.insert(start_index);

        while let Some((current_idx, depth)) = queue.pop_front() {
            if depth > 0 {
                cascade.push((self.graph[current_idx].as_ref(), depth));
            }

            for edge in self.graph.edges_directed(current_idx, direction) {
                let next_idx = match direction {
                    Direction::Outgoing => edge.target(),
                    Direction::Incoming => edge.source(),
                };
                if visited.insert(next_idx) {
                    queue.push_back((next_idx, depth + 1));
                }
            }
        }

        Ok(cascade)
    }

    pub fn detect_loop(&self) -> Vec<Vec<&EventNode>> {
        tarjan_scc(&self.graph)
            .into_iter()
            .filter(|component| component.len() > 1)
            .map(|component| {
                component
                    .into_iter()
                    .filter_map(|idx| self.graph.node_weight(idx))
                    .map(|rc| rc.as_ref())
                    .collect()
            })
            .collect()
    }

    pub fn prune_year(&self, start_year: i32, end_year: i32) -> Self {
        let mut pruned = Self::new();

        for node in self.graph.node_weights() {
            if (start_year..=end_year).contains(&node.year) {
                let _ = pruned.add_event(Rc::clone(node));
            }
        }

        for edge in self.graph.edge_references() {
            let source = &self.graph[edge.source()];
            let target = &self.graph[edge.target()];
            if pruned.id_map.contains_key(&source.id) && pruned.id_map.contains_key(&target.id) {
                let _ = pruned.add_link(&source.id, &target.id, edge.weight().clone());
            }
        }

        pruned
    }

    pub fn shortest_path(&self, from_id: &str, to_id: &str) -> Result<Vec<String>, String> {
        let found = self.find_path(from_id, to_id, |_| 1.0)?;
        Ok(found.map(|(_cost, path)| path).unwrap_or_default())
    }

    pub fn strongest_path(
        &self,
        from_id: &str,
        to_id: &str,
    ) -> Result<Option<(f64, Vec<String>)>, String> {
        let found = self.find_path(from_id, to_id, |edge| {
            -edge.weight.clamp(MIN_WEIGHT, 1.0).ln()
        })?;
        Ok(found.map(|(cost, path)| ((-cost).exp(), path)))
    }

    fn find_path(
        &self,
        from_id: &str,
        to_id: &str,
        edge_cost: impl Fn(&CausalEdge) -> f64,
    ) -> Result<Option<(f64, Vec<String>)>, String> {
        let start = self.index_of(from_id)?;
        let end = self.index_of(to_id)?;

        let found = astar(
            &self.graph,
            start,
            |node| node == end,
            |edge| edge_cost(edge.weight()),
            |_| 0.0,
        );

        Ok(found.map(|(cost, indices)| {
            let ids = indices
                .into_iter()
                .map(|idx| self.graph[idx].id.clone())
                .collect();
            (cost, ids)
        }))
    }

    fn d3_data(&self) -> D3Graph {
        let nodes = self.graph.node_weights().map(Rc::clone).collect();

        let links = self
            .graph
            .edge_references()
            .map(|edge| D3Link {
                source: self.graph[edge.source()].id.clone(),
                target: self.graph[edge.target()].id.clone(),
                edge: edge.weight().clone(),
            })
            .collect();

        D3Graph { nodes, links }
    }
}

#[wasm_bindgen]
impl EventChainGraph {
    #[wasm_bindgen(constructor)]
    pub fn new_wasm() -> Self {
        Self::new()
    }

    #[wasm_bindgen]
    pub fn load_from_str(&mut self, json_str: &str) -> Result<(), JsError> {
        let fixture: GraphFixture = serde_json::from_str(json_str)
            .map_err(|e| JsError::new(&format!("JSON Parse Error: {e}")))?;

        *self = Self::from_fixture(fixture).map_err(|e| JsError::new(&e))?;
        Ok(())
    }

    #[wasm_bindgen]
    pub fn query_ripple_effects_wasm(&self, start_id: &str) -> Result<JsValue, JsError> {
        let cascade = self
            .get_ripple_effects(start_id)
            .map_err(|e| JsError::new(&e))?;
        serde_wasm_bindgen::to_value(&cascade).map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn query_root_causes_wasm(&self, start_id: &str) -> Result<JsValue, JsError> {
        let causes = self
            .get_root_causes(start_id)
            .map_err(|e| JsError::new(&e))?;
        serde_wasm_bindgen::to_value(&causes).map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn get_loops_wasm(&self) -> Result<JsValue, JsError> {
        let loops = self.detect_loop();
        serde_wasm_bindgen::to_value(&loops).map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn prune_year_wasm(&self, start_year: i32, end_year: i32) -> EventChainGraph {
        self.prune_year(start_year, end_year)
    }

    #[wasm_bindgen]
    pub fn export_for_d3(&self) -> Result<JsValue, JsError> {
        serde_wasm_bindgen::to_value(&self.d3_data()).map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn shortest_path_wasm(&self, from_id: &str, to_id: &str) -> Result<JsValue, JsError> {
        let path = self
            .shortest_path(from_id, to_id)
            .map_err(|e| JsError::new(&e))?;
        serde_wasm_bindgen::to_value(&path).map_err(|e| JsError::new(&e.to_string()))
    }

    #[wasm_bindgen]
    pub fn strongest_path_wasm(&self, from_id: &str, to_id: &str) -> Result<JsValue, JsError> {
        let found = self
            .strongest_path(from_id, to_id)
            .map_err(|e| JsError::new(&e))?;
        let (strength, path) = found.unwrap_or((0.0, Vec::new()));
        serde_wasm_bindgen::to_value(&PathResult { path, strength })
            .map_err(|e| JsError::new(&e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Category, LinkType};

    fn event(id: &str, year: i32) -> EventNode {
        EventNode {
            id: id.into(),
            title: format!("Event {id}"),
            year,
            category: Category::Political,
            context: String::new(),
        }
    }

    fn edge(weight: f64) -> CausalEdge {
        CausalEdge {
            link_type: LinkType::DirectCause,
            description: String::new(),
            weight,
        }
    }

    fn graph(events: &[(&str, i32)], links: &[(&str, &str)]) -> EventChainGraph {
        EventChainGraph::from_fixture(GraphFixture {
            events: events.iter().map(|&(id, year)| event(id, year)).collect(),
            links: links
                .iter()
                .map(|&(from, to)| LinkFixture {
                    from: from.into(),
                    to: to.into(),
                    edge: edge(0.5),
                })
                .collect(),
        })
        .expect("test graph is valid")
    }

    fn ids(nodes: &[&EventNode]) -> Vec<String> {
        let mut ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let mut g = EventChainGraph::new();
        g.add_event(Rc::new(event("a", 1900))).unwrap();
        assert!(g.add_event(Rc::new(event("a", 1950))).is_err());
    }

    #[test]
    fn links_to_unknown_events_are_rejected() {
        let mut g = graph(&[("a", 1900)], &[]);
        let err = g.add_link("a", "ghost", edge(0.5)).unwrap_err();
        assert!(err.contains("ghost"), "{err}");
    }

    #[test]
    fn an_event_cannot_cause_itself() {
        let mut g = graph(&[("a", 1900)], &[]);
        let err = g.add_link("a", "a", edge(0.5)).unwrap_err();
        assert!(err.contains("itself"), "{err}");
        assert!(g.detect_loop().is_empty());
    }

    #[test]
    fn from_fixture_reports_a_dangling_link() {
        let result = EventChainGraph::from_fixture(GraphFixture {
            events: vec![event("a", 1900)],
            links: vec![LinkFixture {
                from: "a".into(),
                to: "missing".into(),
                edge: edge(0.5),
            }],
        });
        assert!(result.is_err());
    }

    #[test]
    fn get_event_finds_by_id() {
        let g = graph(&[("a", 1900)], &[]);
        assert_eq!(g.get_event("a").map(|e| e.year), Some(1900));
        assert!(g.get_event("b").is_none());
    }

    #[test]
    fn downstream_events_are_only_direct_consequences() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1920)],
            &[("a", "b"), ("b", "c")],
        );
        let down = g.get_downstream_events("a").unwrap();
        assert_eq!(down.len(), 1);
        assert_eq!(down[0].0.id, "b");
    }

    #[test]
    fn ripple_effects_report_breadth_first_depth() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1920), ("d", 1915)],
            &[("a", "b"), ("b", "c"), ("a", "d"), ("d", "c")],
        );

        let mut ripple: Vec<(String, usize)> = g
            .get_ripple_effects("a")
            .unwrap()
            .into_iter()
            .map(|(n, depth)| (n.id.clone(), depth))
            .collect();
        ripple.sort();

        let expected = [("b", 1), ("c", 2), ("d", 1)].map(|(id, depth)| (id.to_string(), depth));
        assert_eq!(ripple, expected);
        assert!(g.get_ripple_effects("ghost").is_err());
    }

    #[test]
    fn ripple_effects_terminate_on_loops() {
        let g = graph(&[("a", 1900), ("b", 1900)], &[("a", "b"), ("b", "a")]);
        let ripple = g.get_ripple_effects("a").unwrap();
        assert_eq!(ripple.len(), 1, "a is the start, so only b is reported");
    }

    #[test]
    fn root_causes_follow_links_backwards() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1905), ("d", 1920)],
            &[("a", "b"), ("b", "d"), ("c", "d")],
        );

        let mut causes: Vec<(String, usize)> = g
            .get_root_causes("d")
            .unwrap()
            .into_iter()
            .map(|(n, depth)| (n.id.clone(), depth))
            .collect();
        causes.sort();

        let expected = [("a", 2), ("b", 1), ("c", 1)].map(|(id, depth)| (id.to_string(), depth));
        assert_eq!(causes, expected);
        assert!(
            g.get_root_causes("a").unwrap().is_empty(),
            "nothing led to a"
        );
    }

    #[test]
    fn a_forward_in_time_graph_has_no_loops() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1920)],
            &[("a", "b"), ("b", "c"), ("a", "c")],
        );
        assert!(g.detect_loop().is_empty());
    }

    #[test]
    fn same_year_contradictions_are_found_as_loops() {
        let g = graph(
            &[("a", 1900), ("b", 1900), ("c", 1900), ("d", 1950)],
            &[("a", "b"), ("b", "c"), ("c", "a"), ("c", "d")],
        );
        let loops = g.detect_loop();
        assert_eq!(loops.len(), 1);
        assert_eq!(ids(&loops[0]), ["a", "b", "c"]);
    }

    #[test]
    fn prune_year_keeps_the_range_inclusive_and_drops_cut_links() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1920)],
            &[("a", "b"), ("b", "c")],
        );

        let pruned = g.prune_year(1910, 1920);

        assert!(pruned.get_event("a").is_none());
        assert!(pruned.get_event("b").is_some() && pruned.get_event("c").is_some());
        assert_eq!(
            pruned.graph.edge_count(),
            1,
            "a -> b lost its source; b -> c stays"
        );
    }

    #[test]
    fn prune_year_shares_nodes_instead_of_copying() {
        let g = graph(&[("a", 1900)], &[]);
        let pruned = g.prune_year(1800, 2000);
        let original = &g.graph[g.id_map["a"]];
        let shared = &pruned.graph[pruned.id_map["a"]];
        assert!(Rc::ptr_eq(original, shared));
    }

    #[test]
    fn shortest_path_follows_link_direction() {
        let g = graph(
            &[("a", 1900), ("b", 1910), ("c", 1920), ("d", 1930)],
            &[("a", "b"), ("b", "c"), ("c", "d"), ("a", "c")],
        );

        assert_eq!(g.shortest_path("a", "d").unwrap(), ["a", "c", "d"]);
        assert!(
            g.shortest_path("d", "a").unwrap().is_empty(),
            "no chain runs backwards"
        );
        assert_eq!(g.shortest_path("b", "b").unwrap(), ["b"]);
        assert!(g.shortest_path("a", "ghost").is_err());
    }

    fn weak_shortcut() -> EventChainGraph {
        EventChainGraph::from_fixture(GraphFixture {
            events: vec![event("a", 1900), event("b", 1910), event("c", 1920)],
            links: vec![
                LinkFixture {
                    from: "a".into(),
                    to: "c".into(),
                    edge: edge(0.1),
                },
                LinkFixture {
                    from: "a".into(),
                    to: "b".into(),
                    edge: edge(0.9),
                },
                LinkFixture {
                    from: "b".into(),
                    to: "c".into(),
                    edge: edge(0.9),
                },
            ],
        })
        .unwrap()
    }

    #[test]
    fn strongest_path_prefers_strong_links_over_fewer_links() {
        let g = weak_shortcut();

        assert_eq!(g.shortest_path("a", "c").unwrap(), ["a", "c"]);

        let (strength, path) = g.strongest_path("a", "c").unwrap().expect("a chain exists");
        assert_eq!(path, ["a", "b", "c"]);
        assert!(
            (strength - 0.81).abs() < 1e-9,
            "0.9 * 0.9 = 0.81, got {strength}"
        );
    }

    #[test]
    fn strongest_path_handles_missing_chains_zero_weights_and_bad_ids() {
        let g = graph(&[("a", 1900), ("b", 1910)], &[]);
        assert!(g.strongest_path("a", "b").unwrap().is_none());
        assert!(g.strongest_path("a", "ghost").is_err());

        let mut g = graph(&[("a", 1900), ("b", 1910)], &[]);
        g.add_link("a", "b", edge(0.0)).unwrap();
        let (strength, path) = g.strongest_path("a", "b").unwrap().unwrap();
        assert_eq!(path, ["a", "b"]);
        assert!(
            (strength - MIN_WEIGHT).abs() < 1e-9,
            "weight 0 counts as {MIN_WEIGHT}"
        );
    }

    #[test]
    fn a_one_event_chain_has_full_strength() {
        let g = graph(&[("a", 1900)], &[]);
        assert_eq!(
            g.strongest_path("a", "a").unwrap(),
            Some((1.0, vec!["a".to_string()]))
        );
    }

    #[test]
    fn d3_data_uses_ids_for_link_ends() {
        let g = graph(&[("a", 1900), ("b", 1910)], &[("a", "b")]);
        let data = g.d3_data();

        assert_eq!(data.nodes.len(), 2);
        assert_eq!(data.links.len(), 1);
        assert_eq!(
            (data.links[0].source.as_str(), data.links[0].target.as_str()),
            ("a", "b")
        );
    }
}
