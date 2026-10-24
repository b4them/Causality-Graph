use axum::{
    routing::{post, delete},
    Router, Json, http::StatusCode,
    extract::State,
};
use sqlx::{sqlite::SqlitePoolOptions, SqlitePool, Row};
use tower_http::services::ServeDir;
use his::chain::{GraphFixture, LinkFixture};
use his::events::{EventNode, CausalEdge, LinkType};
use his::api_models::*;

#[tokio::main]
async fn main() {

    let pool = SqlitePoolOptions::new()
        .connect("sqlite://graph.db?mode=rwc")
        .await
        .unwrap();

    sqlx::query("
        CREATE TABLE IF NOT EXISTS events (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            year INTEGER NOT NULL,
            category TEXT NOT NULL,
            context TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS links (
            from_id TEXT NOT NULL,
            to_id TEXT NOT NULL,
            link_type TEXT NOT NULL,
            description TEXT NOT NULL,
            weight REAL NOT NULL,
            PRIMARY KEY (from_id, to_id),
            FOREIGN KEY (from_id) REFERENCES events(id),
            FOREIGN KEY (to_id) REFERENCES events(id)
        );
    ").execute(&pool).await.unwrap();

    let app = Router::new()
        .route("/api/graph", axum::routing::get(get_graph))
        .route("/api/expand", post(expand_graph))
        .route("/api/reset", delete(reset_graph))
        .with_state(pool)
        .fallback_service(ServeDir::new("."));

    println!("Server running on http://localhost:3000");

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn expand_graph(State(pool): State<SqlitePool>, Json(payload): Json<ExpandRequest>) -> Result<StatusCode, StatusCode> {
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
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };

    let search_data: WikiSearchResponse = match search_res.json().await {
        Ok(data) => data,
        Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };

    if search_data.query.search.is_empty() {
        eprintln!("Wikipedia found no artciles matching '{}'.", search_query);
        return Err(StatusCode::NOT_FOUND);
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


    let anchor_record = sqlx::query("SELECT id, title FROM events WHERE title = ?")
        .bind(&anchor_event)
        .fetch_optional(&pool)
        .await
        .unwrap_or_default();

    let existing_nodes: String = if let Some(row) = anchor_record {
        let anchor_id: String = row.get("id");

        let neighbor_rows = sqlx::query(
            "SELECT DISTINCT e.id, e.title, e.context 
             FROM events e
             JOIN links l ON e.id = l.from_id OR e.id = l.to_id
             WHERE (l.from_id = ? OR l.to_id = ?) AND e.id != ?
             LIMIT 15"
        )
        .bind(&anchor_id)
        .bind(&anchor_id)
        .bind(&anchor_id)
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        neighbor_rows.into_iter()
            .map(|r| format!("- ID: {}, Title: '{}'\n  Historical Context: {}", 
                r.get::<String, _>("id"), 
                r.get::<String, _>("title"),
                r.get::<String, _>("context")
            ))
            .collect::<Vec<String>>()
            .join("\n\n")
    } else {
        let fallback_rows = sqlx::query("SELECT id, title FROM events ORDER BY RANDOM() LIMIT 20")
            .fetch_all(&pool)
            .await
            .unwrap_or_default();

        fallback_rows.into_iter()
            .map(|r| format!("- ID: {}, Title: '{}'", r.get::<String, _>("id"), r.get::<String, _>("title")))
            .collect::<Vec<String>>()
            .join("\n")
    };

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
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };

    let ollama_data: OllamaResponse = ollama_res.json().await.unwrap();
    let mut fixture: GraphFixture = serde_json::from_str(&ollama_data.response).unwrap();

    let linked_ids: std::collections::HashSet<String> = fixture.links.iter()
        .flat_map(|link| vec![link.from.clone(), link.to.clone()])
        .collect();

    fixture.events.retain(|event| linked_ids.contains(&event.id));

    for event in fixture.events {
        let _ = sqlx::query("INSERT OR IGNORE INTO events (id, title, year, category, context) VALUES (?, ?, ?, ?, ?)")
            .bind(event.id)
            .bind(event.title)
            .bind(event.year)
            .bind(event.category)
            .bind(event.context)
            .execute(&pool)
            .await
            .map_err(|e| {
                eprintln!("DB Error: {}", e);
                StatusCode::INTERNAL_SERVER_ERROR
        })?;
    }

    for link in fixture.links {
        let link_type_str = match link.edge.link_type {
            LinkType::DirectCause => "DirectCause",
            LinkType::Catalyst => "Catalyst",
            LinkType::Disruption => "Disruption",
        };

        let _ = sqlx::query("INSERT OR IGNORE INTO links (from_id, to_id, link_type, description, weight) VALUES (?, ?, ?, ?, ?)")
            .bind(link.from)
            .bind(link.to)
            .bind(link_type_str)
            .bind(link.edge.description)
            .bind(link.edge.weight)
            .execute(&pool)
            .await;
    }

    println!("Graph Sucessfully expanded with {}!", anchor_event);
    Ok(StatusCode::OK)
}

async fn reset_graph(State(pool): State<SqlitePool>) -> StatusCode {
    let _ = sqlx::query("DELETE FROM links").execute(&pool).await;
    let _ = sqlx::query("DELETE FROM events").execute(&pool).await;

    println!("Master graph deleted from database.");
    StatusCode::OK
}

async fn get_graph(State(pool): State<SqlitePool>) -> Json<GraphFixture> {
    let events_records = sqlx::query("SELECT id, title, year, category, context FROM events")
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

    let events = events_records.into_iter().map(|row| EventNode {
        id: row.get("id"),
        title: row.get("title"),
        year: row.get("year"),
        category: row.get("category"),
        context: row.get("context"),
    }).collect();

    let links_records = sqlx::query("SELECT from_id, to_id, link_type, description, weight FROM links")
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

    let links = links_records.into_iter().map(|row| LinkFixture {
        from: row.get("from_id"),
        to: row.get("to_id"),
        edge: CausalEdge {
            link_type: match row.get::<String, _>("link_type").as_str() {
                "Catalyst" => LinkType::Catalyst,
                "Disruption" => LinkType::Disruption,
                _ => LinkType::DirectCause,
            },
            description: row.get("description"),
            weight: row.get::<f64, _>("weight") as f32,        }
    }).collect();

    Json(GraphFixture { events, links })
}
