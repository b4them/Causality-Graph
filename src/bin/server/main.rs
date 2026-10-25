mod api_models;
mod db;
mod error;
mod expansion;
mod handlers;
mod ollama;
mod wiki;

use std::{env, path::Path, sync::Arc, time::Duration};

use axum::{
    Router,
    routing::{delete, get, post},
};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};
use tower_http::services::ServeDir;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(180);

const USER_AGENT: &str = "EventChainKnowledgeGraph/1.0 (https://github.com/b4them/Causality-Graph/tree/main)";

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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env();

    if !Path::new(&config.static_dir).is_dir() {
        eprintln!(
            "Warning: static directory '{}' not found. Run the server from the project root \
             and make sure index.html (and pkg/) live inside it.",
            config.static_dir
        );
    }

    let pool = SqlitePoolOptions::new()
        .connect(&config.database_url)
        .await?;
    db::init_schema(&pool).await?;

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
        .route("/api/graph", get(handlers::get_graph))
        .route("/api/expand", post(handlers::expand_graph))
        .route("/api/reset", delete(handlers::reset_graph))
        .with_state(state)
        .fallback_service(ServeDir::new(static_dir));

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    println!("Server running on http://{bind_addr}");
    axum::serve(listener, app).await?;

    Ok(())
}
