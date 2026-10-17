use axum::{
    routing::{post, delete},
    Router, Json, http::StatusCode,
};
use std::fs::File;
use std::path::Path;
use tower_http::services::ServeDir;
use his::chain::GraphFixture;
use his::api_models::*;

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/api/expand", post(expand_graph))
        .route("/api/reset", delete(reset_graph))
        .fallback_service(ServeDir::new("."));

    println!("Server running on http://localhost:3000");

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn expand_graph(Json(payload): Json<ExpandRequest>) -> StatusCode {
    println!("Recieved request to expand graph using anchor: {}", payload.topic);
    let client = reqwest::Client::new();

    let year_str = payload.year.unwrap_or_default();
    let search_query = if year_str.is_empty() {
        payload.topic.clone()
    } else {
        format!("{} {}", payload.topic, year_str)
    };

    let search_url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&utf8=&format=json",
        urlencoding::encode(&search_query)
    );

    let search_res = match client.get(&search_url)
        .header("User-Agent", "EventChainKnowledgeGraph/1.0 (learning_project)")
        .send().await {
            Ok(res) => res,
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR,
    };

    let search_data: WikiSearchResponse = match search_res.json().await {
        Ok(data) => data,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR,
    };

    if search_data.query.search.is_empty() {
        eprintln!("Wikipedia found no artciles matching '{}'.", search_query);
        return StatusCode::NOT_FOUND;
    }

    let official_title = search_data.query.search[0].title.clone();
    let anchor_event = official_title.clone();
    println!("Resolved to official article: '{}'", official_title);

    let extract_url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&prop=extracts&exintro=true&explaintext=true&titles={}&format=json&formatversion=2",
        urlencoding::encode(&official_title)
    );

    let extract_res = client.get(&extract_url)
        .header("User-Agent", "EventChainKnowledgeGraph/1.0 (learning_project)")
        .send().await.unwrap();
    let wiki_data: WikiResponse = extract_res.json().await.unwrap();
    let page = &wiki_data.query.pages[0];

    let filepath = "fixtures/generated_dataset.json";
    let mut master_fixture: GraphFixture = if Path::new(filepath).exists() {
        let file = File::open(filepath).unwrap();
        serde_json::from_reader(file).unwrap_or(GraphFixture { events: vec![], links: vec![] })
    } else {
        GraphFixture { events: vec![], links: vec![] }
    };

    let existing_nodes: String = master_fixture.events.iter()
        .map(|e| format!("- ID: {}, Title: '{}'", e.id, e.title))
        .collect::<Vec<String>>()
        .join("\n");

    let existing_context = if existing_nodes.is_empty() {
        "No existing events in the graph yet.".to_string()
    } else {
        format!("EXISTING GRAPH EVENTS: \n{}", existing_nodes)
    };

    let prompt = format!(
        "You are an expert political economy historian expanding a Knowledge Graph. Your task is to map the immediate causes and consequences of a specific ANCHOR EVENT: '{}'.\n\
        Read this text:\n\n{}\n\n\
        {}\n\n\
        RULES:\n\
        1. ANCHOR-CENTRIC HUB: Every extracted link MUST connect directly to the Anchor Event. You are building a hub-and-spoke model. Do not extract isolated webs.\n\
        2. GLOBAL SPECIFICITY (CRITICAL): The 'title' field MUST be globally unambiguous. Always specify the nation or exact historical name. NEVER append the year to the title string; you must use the dedicated 'year' integer field.\n\
        3. STRICT CHRONOLOGY: The 'year' of the source ('from') event MUST be less than or equal to the 'year' of the target ('to') event.\n\
        4. EXTENSIVE CONTEXT: The 'context' field MUST be a detailed paragraph (at least 2 to 3 sentences) synthesizing the who, what, when, and why.\n\
        5. DETAILED MECHANISMS: The edge 'description' MUST thoroughly explain the causal relationship in at least 2 sentences.\n\
        6. GRAPH INTEGRITY: Every 'from' and 'to' ID MUST precisely match an 'id' in your events array.\n\
        7. ENTITY RESOLUTION: You MUST review the EXISTING GRAPH EVENTS. If the Anchor Event or any newly extracted event conceptually matches an existing node, you MUST reuse that existing node's exact 'id' and 'title'.\n\
        8. MAXIMUM SPRAWL: Extract a MAXIMUM of 4 to 6 of the most significant macro-events.",
        anchor_event, page.extract, existing_context
    );

    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "events": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "title": { "type": "string" },
                        "year": { "type": "integer" },
                        "category": { 
                            "type": "string",
                            "enum": ["Political", "Economic", "Demographic", "Environmental"]
                        },
                        "context": { "type": "string" }
                    },
                    "required": ["id", "title", "year", "category", "context"]
                }
            },
            "links": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "from": { "type": "string" },
                        "to": { "type": "string" },
                        "edge": {
                            "type": "object",
                            "properties": {
                                "link_type": { 
                                    "type": "string",
                                    "enum": ["DirectCause", "Catalyst", "Disruption"]
                                },
                                "description": { "type": "string" },
                                "weight": { "type": "number" }
                            },
                            "required": ["link_type", "description", "weight"]
                        }
                    },
                    "required": ["from", "to", "edge"]
                }
            }
        },
        "required": ["events", "links"]
    });

    let ollama_payload = serde_json::json!({
        "model": "llama3.1",
        "prompt": prompt,
        "stream": false,
        "format": schema,
        "options": { "temperature": 0.0, "top_p": 0.1 }
    });

    let ollama_res = match client.post("http://localhost:11434/api/generate")
        .json(&ollama_payload)
        .send().await {
            Ok(res) => res,
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR,
    };

    let ollama_data: OllamaResponse = ollama_res.json().await.unwrap();
    let mut fixture: GraphFixture = serde_json::from_str(&ollama_data.response).unwrap();

    let linked_ids: std::collections::HashSet<String> = fixture.links.iter()
        .flat_map(|link| vec![link.from.clone(), link.to.clone()])
        .collect();

    fixture.events.retain(|event| linked_ids.contains(&event.id));

    for new_event in fixture.events {
        if !master_fixture.events.iter().any(|e| e.id == new_event.id) {
            master_fixture.events.push(new_event);
        }
    }
    master_fixture.links.extend(fixture.links);

    let file = File::create(filepath).unwrap();
    serde_json::to_writer_pretty(file, &master_fixture).unwrap();

    println!("Graph Sucessfully expanded with {}!", anchor_event);
    StatusCode::OK
}

async fn reset_graph() -> StatusCode {
    let filepath = "fixtures/generated_dataset.json";
    if std::path::Path::new(filepath).exists() {
        let _ = std::fs::remove_file(filepath);
        println!("Master graph deleted.");
    }
    StatusCode::OK
}
