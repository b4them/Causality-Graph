use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use his::api_models::*;
use his::chain::{GraphFixture, LinkFixture};
use his::events::{Category, CausalEdge, EventNode, LinkType};
use his::expansion::{KnownEvent, LlmExpansion};
use his::wiki::{choose_article, truncate_text};
use serde::Serialize;
use sqlx::{sqlite::SqlitePoolOptions, SqlitePool};
use std::{collections::HashSet, env, path::Path, sync::Arc, time::Duration};
use tower_http::services::ServeDir;

const WIKI_TIMEOUT: Duration = Duration::from_secs(15);

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(180);

const USER_AGENT: &str = "EventChainKnowledgeGraph/1.0 (learning_project)";

const MAX_EXTRACT_CHARS: usize = 6000;

const LINKED_LIMIT: i64 = 15;

const OTHERS_LIMIT: usize = 60;

const ANSWER_TOKEN_BUDGET: usize = 1500;

struct Config {
    database_url: String,
    bind_addr: String,
    static_dir: String,
    ollama_url: String,
    ollama_model: String,
    ollama_num_ctx: u32,
}

impl Config {
    fn from_env() -> Self {
        Self {
            database_url: env_or("DATABASE_URL", "sqlite://graph.db?mode=rwc"),
            bind_addr: env_or("BIND_ADDR", "127.0.0.1:3000"),
            static_dir: env_or("STATIC_DIR", "web"),
            ollama_url: env_or("OLLAMA_URL", "http://localhost:11434")
                .trim_end_matches('/')
                .to_string(),
            ollama_model: env_or("OLLAMA_MODEL", "llama3.1"),
            ollama_num_ctx: env_or("OLLAMA_NUM_CTX", "8192").parse().unwrap_or(8192),
        }
    }
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
    http: reqwest::Client,
    config: Arc<Config>,
}

async fn init_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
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
    ").execute(pool).await?;
 
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>>{

    let config = Config::from_env();

    if !Path::new(&config.static_dir).is_dir() {
        eprintln!(
            "Warning: static directory '{}' not found. Run the server from the project root \
             and make sure index.html (and pkg/) live inside it.",
            config.static_dir
        );

    }

    let pool = SqlitePoolOptions::new().connect(&config.database_url).await?;
    init_schema(&pool).await?;

    let http = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(DEFAULT_TIMEOUT)
        .build()?;

    let bind_addr = config.bind_addr.clone();
    let static_dir = config.static_dir.clone();

    let state = AppState {
        pool,
        http,
        config: Arc::new(config),
    };

    let app = Router::new()
        .route("/api/graph", get(get_graph))
        .route("/api/expand", post(expand_graph))
        .route("/api/reset", delete(reset_graph))
        .with_state(state)
        .fallback_service(ServeDir::new(static_dir));

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    println!("Server running on http://{bind_addr}");
    axum::serve(listener, app).await?;

    Ok(())
}

#[derive(Debug)]
enum AppError {
    BadRequest(String),
    NotFound(String),
    Upstream(String),
    Db(sqlx::Error),
    Corrupt(String),
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AppError::BadRequest(msg) => write!(f, "bad request: {msg}"),
            AppError::NotFound(msg) => write!(f, "not found: {msg}"),
            AppError::Upstream(msg) => write!(f, "upstream error: {msg}"),
            AppError::Db(err) => write!(f, "database error: {err}"),
            AppError::Corrupt(msg) => write!(f, "corrupt data: {msg}"),

        }
    }
}

impl std::error::Error for AppError {}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        eprintln!("{}", self);

        let (status, message) = match &self {
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            AppError::Upstream(msg) => (StatusCode::BAD_GATEWAY, msg.clone()),
            AppError::Db(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Database error (see the server log for details).".to_string(),
            ),
            AppError::Corrupt(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Stored data is invalid (see the server log for details).".to_string(),
            ),

        };
        (status, message).into_response()
    }

}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        AppError::Db(err)
    }
}

impl From<reqwest::Error> for AppError {
    fn from(err: reqwest::Error) -> Self {
        AppError::Upstream(err.to_string())
    }
}

#[derive(Serialize)]
struct ExpandSummary {
    events_added: u64,
    links_added: u64,
    links_already_present: u64,
    items_rejected: u64,
}

async fn expand_graph(State(app): State<AppState>, Json(payload): Json<ExpandRequest>) -> Result<Json<ExpandSummary>, AppError> {
    println!(
        "Recieved request to expand graph: topic={:?}, anchor_id={:?}, replace={}",
        payload.topic, payload.anchor_id, payload.replace
    );

    let target = resolve_target(&app.pool, &payload).await?;
    let anchor = target.anchor.as_ref();

    let article = find_article(&app, &target).await?;
    let extract = match &article {
        Some(title) => {
            println!("Resolved to official article: '{}'", title);
            Some(fetch_extract(&app, title).await?)
        }
        None => None,
    };

    let (existing_context, existing) = if payload.replace {
        ("No existing events in the graph yet.".to_string(), Vec::new())
    } else {
        build_existing_context(&app.pool, anchor).await?
    };

    let anchor_title = anchor
        .map(|a| a.title.as_str())
        .or(article.as_deref())
        .unwrap_or(target.title.as_str());

    let prompt = build_prompt(&PromptParts {
        anchor_title,
        anchor_year: anchor.map(|a| a.year),
        anchor_context: target.anchor_context.as_deref(),
        article: article.as_deref().zip(extract.as_deref()),
        existing_context: &existing_context,
    });

    let approx_tokens = prompt.chars().count() / 4;
    println!("Prompt size: ~{} tokens (context window {}).", approx_tokens, app.config.ollama_num_ctx);
    if approx_tokens + ANSWER_TOKEN_BUDGET > app.config.ollama_num_ctx as usize {
        eprintln!("Warning: the prompt may not leave room for the answer; Ollama silently drops the start of a prompt that is too long.");
    }

    let expansion = call_ollama(&app, &prompt).await?;

    let (fixture, report) = expansion.into_fixture(anchor, &existing);
    for reason in &report.rejected {
        eprintln!("rejected {reason}");
    }

    if fixture.links.is_empty() {
        return Err(AppError::Upstream(format!(
            "The model produced no usable links ({} items were rejected; see the server log).",
            report.rejected.len()
        )));
    }

    let summary = persist_expansion(&app.pool, &fixture, payload.replace, report.rejected.len()).await?;

    println!(
        "Graph Sucessfully expanded with {}! ({} events added, {} links added, {} links already present, {} items rejected)",
        anchor_title, summary.events_added, summary.links_added, summary.links_already_present, summary.items_rejected
    );
    Ok(Json(summary))
}

#[derive(sqlx::FromRow)]
struct ContextRow {
    id: String,
    title: String,
    year: i32,
    context: String,
}

#[derive(sqlx::FromRow)]
struct NodeRow {
    id: String,
    title: String,
    year: i32,
}

impl From<ContextRow> for KnownEvent {
    fn from(row: ContextRow) -> Self {
        KnownEvent { id: row.id, title: row.title, year: row.year }
    }
}

impl From<NodeRow> for KnownEvent {
    fn from(row: NodeRow) -> Self {
        KnownEvent { id: row.id, title: row.title, year: row.year }
    }
}

struct Target {
    title: String,
    search_query: String,
    anchor: Option<KnownEvent>,
    anchor_context: Option<String>,
}

fn with_year(topic: &str, year: Option<&str>) -> String {
    match year {
        Some(y) => format!("{topic} {y}"),
        None => topic.to_string(),
    }
}

fn target_from_node(row: ContextRow) -> Target {
    Target {
        title: row.title.clone(),
        search_query: format!("{} {}", row.title, row.year),
        anchor_context: Some(row.context.clone()),
        anchor: Some(row.into()),
    }
}

fn target_from_topic(topic: &str, year: Option<&str>) -> Target {
    Target {
        title: topic.to_string(),
        search_query: with_year(topic, year),
        anchor: None,
        anchor_context: None,
    }
}

async fn resolve_target(pool: &SqlitePool, req: &ExpandRequest) -> Result<Target, AppError> {
    let topic = req.topic.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let year_text = req.year.as_deref().map(str::trim).filter(|y| !y.is_empty());

    if req.replace {
        let topic = topic
            .ok_or_else(|| AppError::BadRequest("'replace' needs a 'topic' to research.".into()))?;
        return Ok(target_from_topic(topic, year_text));
    }

    if let Some(id) = req.anchor_id.as_deref() {
        let node = sqlx::query_as::<_, ContextRow>("SELECT id, title, year, context FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("No event with id '{id}' in the graph.")))?;
        return Ok(target_from_node(node));
    }

    let topic = topic
        .ok_or_else(|| AppError::BadRequest("Send either 'anchor_id' or 'topic'.".into()))?;

    let year: Option<i32> = year_text.and_then(|y| y.parse().ok());

    let existing = sqlx::query_as::<_, ContextRow>(
        "SELECT id, title, year, context FROM events WHERE title = ? AND (? IS NULL OR year = ?) LIMIT 1",
    )
    .bind(topic)
    .bind(year)
    .bind(year)
    .fetch_optional(pool)
    .await?;

    match existing {
        Some(node) => Ok(target_from_node(node)),
        None => Ok(target_from_topic(topic, year_text)),
    }
}

async fn search_wikipedia(app: &AppState, search_query: &str) -> Result<Vec<String>, AppError> {
    let url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&srlimit=5&utf8=&format=json",
        urlencoding::encode(search_query)
    );

    let data: WikiSearchResponse = app
        .http
        .get(&url)
        .timeout(WIKI_TIMEOUT)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    Ok(data.query.search.into_iter().map(|hit| hit.title).collect())
}

async fn find_article(app: &AppState, target: &Target) -> Result<Option<String>, AppError> {
    let hits = search_wikipedia(app, &target.search_query).await?;

    if let Some(title) = choose_article(&hits, &target.title) {
        return Ok(Some(title.to_string()));
    }

    if target.anchor.is_some() {
        println!(
            "No Wikipedia article clearly about '{}' (top hits: {:?}); using the stored description instead.",
            target.title, hits
        );
        return Ok(None);
    }

    match hits.into_iter().next() {
        Some(top) => Ok(Some(top)),
        None => Err(AppError::NotFound(format!(
            "Wikipedia found no articles matching '{}'.",
            target.search_query
        ))),
    }
}

async fn fetch_extract(app: &AppState, title: &str) -> Result<String, AppError> {
    let url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&prop=extracts&explaintext=true&titles={}&format=json&formatversion=2",
        urlencoding::encode(title)
    );

    let data: WikiResponse = app
        .http
        .get(&url)
        .timeout(WIKI_TIMEOUT)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let page = data
        .query
        .pages
        .into_iter()
        .next()
        .ok_or_else(|| AppError::NotFound(format!("Wikipedia returned no page for '{title}'.")))?;

    if page.extract.trim().is_empty() {
        return Err(AppError::NotFound(format!(
            "Wikipedia article '{title}' has no text extract."
        )));
    }

    Ok(truncate_text(&page.extract, MAX_EXTRACT_CHARS).to_string())
}

async fn build_existing_context(
    pool: &SqlitePool,
    anchor: Option<&KnownEvent>,
) -> Result<(String, Vec<KnownEvent>), AppError> {
    let mut known: Vec<KnownEvent> = Vec::new();
    let mut sections: Vec<String> = Vec::new();

    if let Some(anchor) = anchor {
        known.push(anchor.clone());

        let linked = sqlx::query_as::<_, ContextRow>(
            "SELECT DISTINCT e.id, e.title, e.year, e.context
             FROM events e
             JOIN links l ON e.id = l.from_id OR e.id = l.to_id
             WHERE (l.from_id = ? OR l.to_id = ?) AND e.id != ?
             LIMIT ?",
        )
        .bind(&anchor.id)
        .bind(&anchor.id)
        .bind(&anchor.id)
        .bind(LINKED_LIMIT)
        .fetch_all(pool)
        .await?;

        if !linked.is_empty() {
            let body = linked
                .iter()
                .map(|row| format!("- '{}' ({})\n  Historical Context: {}", row.title, row.year, row.context))
                .collect::<Vec<String>>()
                .join("\n\n");
            sections.push(format!("ALREADY LINKED TO THE ANCHOR EVENT:\n{body}"));
        }

        known.extend(linked.into_iter().map(KnownEvent::from));
    }

    let fetch_limit = (OTHERS_LIMIT + known.len()) as i64;
    let others: Vec<NodeRow> = match anchor {
        Some(anchor) => {
            sqlx::query_as::<_, NodeRow>(
                "SELECT id, title, year FROM events ORDER BY ABS(year - ?), year LIMIT ?",
            )
            .bind(anchor.year)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, NodeRow>("SELECT id, title, year FROM events ORDER BY year LIMIT ?")
                .bind(fetch_limit)
                .fetch_all(pool)
                .await?
        }
    };

    let already_listed: HashSet<String> = known.iter().map(|k| k.id.clone()).collect();
    let others: Vec<KnownEvent> = others
        .into_iter()
        .map(KnownEvent::from)
        .filter(|k| !already_listed.contains(&k.id))
        .take(OTHERS_LIMIT)
        .collect();

    if !others.is_empty() {
        let body = others
            .iter()
            .map(|k| format!("- '{}' ({})", k.title, k.year))
            .collect::<Vec<String>>()
            .join("\n");
        sections.push(format!("OTHER EVENTS ALREADY IN THE GRAPH:\n{body}"));
    }
    known.extend(others);

    let text = if sections.is_empty() {
        "No existing events in the graph yet.".to_string()
    } else {
        sections.join("\n\n")
    };

    Ok((text, known))
}

struct PromptParts<'a> {
    anchor_title: &'a str,
    anchor_year: Option<i32>,
    anchor_context: Option<&'a str>,
    article: Option<(&'a str, &'a str)>,
    existing_context: &'a str,
}

fn build_prompt(parts: &PromptParts) -> String {
    let anchor_label = match parts.anchor_year {
        Some(year) => format!("'{}' ({})", parts.anchor_title, year),
        None => format!("'{}'", parts.anchor_title),
    };

    let source = match (parts.article, parts.anchor_context) {
        (Some((title, text)), Some(stored)) => format!(
            "Read this text from the Wikipedia article '{title}':\n\n{text}\n\n\
            The graph currently describes the Anchor Event as: {stored}"
        ),
        (Some((title, text)), None) => {
            format!("Read this text from the Wikipedia article '{title}':\n\n{text}")
        }
        (None, Some(stored)) => format!(
            "No Wikipedia article about this event was found. Work from your own historical knowledge, \
            starting from what the graph already says about the Anchor Event:\n\n{stored}"
        ),
        (None, None) => "No source text is available. Work from your own historical knowledge.".to_string(),
    };

    format!(
        "You are an expert political economy historian expanding a Knowledge Graph. Your task is to map the immediate causes and consequences of a specific ANCHOR EVENT: {}.\n\
        {}\n\n\
        EVENTS ALREADY IN THE GRAPH:\n{}\n\n\
        OUTPUT FORMAT:\n\
        - 'anchor': the Anchor Event itself.\n\
        - 'causes': events that led to the Anchor Event.\n\
        - 'consequences': events that the Anchor Event led to.\n\
        Each cause or consequence is ONE event together with its connection to the Anchor Event. Never describe connections between two other events.\n\n\
        RULES:\n\
        1. GLOBAL SPECIFICITY (CRITICAL): The 'title' field MUST be globally unambiguous. Always specify the nation or exact historical name, and write new names in full, never as abbreviations or acronyms (write 'Russian Socialist Federative Soviet Republic', not 'RSFSR'). NEVER append the year to the title string; you must use the dedicated 'year' integer field.\n\
        2. STRICT CHRONOLOGY: A cause's 'year' MUST be less than or equal to the Anchor Event's year. A consequence's 'year' MUST be greater than or equal to the Anchor Event's year.\n\
        3. EXTENSIVE CONTEXT: The 'context' field MUST be a detailed paragraph (at least 2 to 3 sentences) synthesizing the who, what, when, and why.\n\
        4. DETAILED MECHANISMS: The 'description' MUST thoroughly explain, in at least 2 sentences, how this event led to the Anchor Event (for a cause) or resulted from it (for a consequence).\n\
        5. CAUSAL WEIGHT: 'weight' is the strength of the link from 0.0 to 1.0. 1.0 means the later event almost certainly would not have happened without the earlier one; 0.5 means it was one important factor among several; 0.1 means it was a minor contributing factor.\n\
        6. ENTITY RESOLUTION: If a cause or consequence is the same historical event as one listed under EVENTS ALREADY IN THE GRAPH, even if it is listed under a different name or an abbreviation, copy the listed title EXACTLY instead of writing a new one. Never list the Anchor Event itself as a cause or consequence.\n\
        7. MAXIMUM SPRAWL: Extract a MAXIMUM of 4 to 6 of the most significant macro-events in total.",
        anchor_label, source, parts.existing_context
    )
}

fn graph_schema() -> serde_json::Value {
    // Generated from the Rust enums, so the schema can't drift from the types.
    let categories = Category::ALL.map(Category::as_str);
    let link_types = LinkType::ALL.map(LinkType::as_str);

    let event = serde_json::json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "year": { "type": "integer" },
            "category": { "type": "string", "enum": categories },
            "context": { "type": "string" }
        },
        "required": ["title", "year", "category", "context"]
    });

    let related = serde_json::json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" },
            "year": { "type": "integer" },
            "category": { "type": "string", "enum": categories },
            "context": { "type": "string" },
            "link_type": { "type": "string", "enum": link_types },
            "description": { "type": "string" },
            "weight": { "type": "number", "minimum": 0, "maximum": 1 }
        },
        "required": ["title", "year", "category", "context", "link_type", "description", "weight"]
    });

    serde_json::json!({
        "type": "object",
        "properties": {
            "anchor": event,
            "causes": { "type": "array", "items": related },
            "consequences": { "type": "array", "items": related }
        },
        "required": ["anchor", "causes", "consequences"]
    })
}

async fn call_ollama(app: &AppState, prompt: &str) -> Result<LlmExpansion, AppError> {
    let url = format!("{}/api/generate", app.config.ollama_url);
    let model = &app.config.ollama_model;

    let payload = serde_json::json!({
        "model": model,
        "prompt": prompt,
        "stream": false,
        "format": graph_schema(),
        "options": { "temperature": 0.0, "top_p": 0.1, "num_ctx": app.config.ollama_num_ctx }
    });

    let res = app
        .http
        .post(&url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| {
            AppError::Upstream(format!("could not reach Ollama at {}: {e}", app.config.ollama_url))
        })?;

    if !res.status().is_success() {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        return Err(AppError::Upstream(format!("Ollama returned {status}: {body}")));
    }

    let body: OllamaResponse = res.json().await?;

    serde_json::from_str(&body.response).map_err(|e| {
        AppError::Upstream(format!("the model's output didn't match the graph schema: {e}"))
    })
}

async fn persist_expansion(
    pool: &SqlitePool,
    fixture: &GraphFixture,
    replace: bool,
    items_rejected: usize,
) -> Result<ExpandSummary, AppError> {
    let mut tx = pool.begin().await?;

    if replace {
        sqlx::query("DELETE FROM links").execute(&mut *tx).await?;
        sqlx::query("DELETE FROM events").execute(&mut *tx).await?;
    }

    let mut events_added = 0u64;
    for event in &fixture.events {
        let result = sqlx::query(
            "INSERT OR IGNORE INTO events (id, title, year, category, context) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&event.id)
        .bind(&event.title)
        .bind(event.year)
        .bind(event.category.as_str())
        .bind(&event.context)
        .execute(&mut *tx)
        .await?;

        events_added += result.rows_affected();
    }

    let mut links_added = 0u64;
    let mut links_already_present = 0u64;

    for link in &fixture.links {
        let result = sqlx::query(
            "INSERT OR IGNORE INTO links (from_id, to_id, link_type, description, weight) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&link.from)
        .bind(&link.to)
        .bind(link.edge.link_type.as_str())
        .bind(&link.edge.description)
        .bind(link.edge.weight)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            links_already_present += 1;
        } else {
            links_added += 1;
        }
    }

    tx.commit().await?;

    Ok(ExpandSummary {
        events_added,
        links_added,
        links_already_present,
        items_rejected: items_rejected as u64,
    })
}

async fn reset_graph(State(app): State<AppState>) -> Result<StatusCode, AppError> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("DELETE FROM links").execute(&mut *tx).await?;
    sqlx::query("DELETE FROM events").execute(&mut *tx).await?;
    tx.commit().await?;

    println!("Master graph deleted from database.");
    Ok(StatusCode::OK)
}

#[derive(sqlx::FromRow)]
struct EventRow {
    id: String,
    title: String,
    year: i32,
    category: String,
    context: String,
}

#[derive(sqlx::FromRow)]
struct LinkRow {
    from_id: String,
    to_id: String,
    link_type: String,
    description: String,
    weight: f64,
}

impl TryFrom<EventRow> for EventNode {
    type Error = AppError;

    fn try_from(row: EventRow) -> Result<Self, Self::Error> {
        let category = row
            .category
            .parse::<Category>()
            .map_err(|e| AppError::Corrupt(format!("event '{}': {e}", row.id)))?;

        Ok(EventNode {
            id: row.id,
            title: row.title,
            year: row.year,
            category,
            context: row.context,
        })
    }
}

impl TryFrom<LinkRow> for LinkFixture {
    type Error = AppError;

    fn try_from(row: LinkRow) -> Result<Self, Self::Error> {
        let link_type = row.link_type.parse::<LinkType>().map_err(|e| {
            AppError::Corrupt(format!("link '{}' -> '{}': {e}", row.from_id, row.to_id))
        })?;

        Ok(LinkFixture {
            from: row.from_id,
            to: row.to_id,
            edge: CausalEdge {
                link_type,
                description: row.description,
                weight: row.weight,
            },
        })
    }
}

async fn get_graph(State(app): State<AppState>) -> Result<Json<GraphFixture>, AppError> {
    let event_rows = sqlx::query_as::<_, EventRow>(
        "SELECT id, title, year, category, context FROM events",
    )
    .fetch_all(&app.pool)
    .await?;

    let link_rows = sqlx::query_as::<_, LinkRow>(
        "SELECT from_id, to_id, link_type, description, weight FROM links",
    )
    .fetch_all(&app.pool)
    .await?;

    let events = event_rows
        .into_iter()
        .map(EventNode::try_from)
        .collect::<Result<Vec<EventNode>, AppError>>()?;

    let links = link_rows
        .into_iter()
        .map(LinkFixture::try_from)
        .collect::<Result<Vec<LinkFixture>, AppError>>()?;

    Ok(Json(GraphFixture { events, links }))
}
