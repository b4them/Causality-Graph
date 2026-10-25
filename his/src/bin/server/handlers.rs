use std::collections::HashSet;

use axum::{Json, extract::State, http::StatusCode};
use his::chain::GraphFixture;

use crate::AppState;
use crate::api_models::{ExpandRequest, ExpandSummary};
use crate::db::{self, ContextRow};
use crate::error::AppError;
use crate::expansion::KnownEvent;
use crate::ollama::{self, PromptParts};
use crate::wiki;

const LINKED_LIMIT: i64 = 15;

const OTHERS_LIMIT: usize = 60;

pub async fn get_graph(State(app): State<AppState>) -> Result<Json<GraphFixture>, AppError> {
    Ok(Json(db::load_graph(&app.pool).await?))
}

pub async fn reset_graph(State(app): State<AppState>) -> Result<StatusCode, AppError> {
    db::clear(&app.pool).await?;
    println!("Master graph deleted from database.");
    Ok(StatusCode::OK)
}

pub async fn expand_graph(
    State(app): State<AppState>,
    Json(payload): Json<ExpandRequest>,
) -> Result<Json<ExpandSummary>, AppError> {
    println!(
        "Received request to expand graph: topic={:?}, anchor_id={:?}, replace={}",
        payload.topic, payload.anchor_id, payload.replace
    );

    let target = resolve_target(&app.pool, &payload).await?;
    let anchor = target.anchor.as_ref();

    let article =
        wiki::find_article(&app, &target.title, &target.search_query, anchor.is_some()).await?;
    let extract = match &article {
        Some(title) => {
            println!("Resolved to official article: '{title}'");
            Some(wiki::fetch_extract(&app, title).await?)
        }
        None => None,
    };

    let (existing_context, existing) = if payload.replace {
        (
            "No existing events in the graph yet.".to_string(),
            Vec::new(),
        )
    } else {
        build_existing_context(&app.pool, anchor).await?
    };

    let anchor_title = anchor
        .map(|a| a.title.as_str())
        .or(article.as_deref())
        .unwrap_or(target.title.as_str());

    let prompt = ollama::build_prompt(&PromptParts {
        anchor_title,
        anchor_year: anchor.map(|a| a.year),
        anchor_context: target.anchor_context.as_deref(),
        article: article.as_deref().zip(extract.as_deref()),
        existing_context: &existing_context,
    });
    let expansion = ollama::call_ollama(&app, &prompt).await?;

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

    // 6. Store it.
    let counts = db::save_expansion(&app.pool, &fixture, payload.replace).await?;
    let summary = ExpandSummary {
        events_added: counts.events_added,
        links_added: counts.links_added,
        links_already_present: counts.links_already_present,
        items_rejected: report.rejected.len() as u64,
    };

    println!(
        "Graph successfully expanded with {anchor_title}! ({} events added, {} links added, {} links already present, {} items rejected)",
        summary.events_added,
        summary.links_added,
        summary.links_already_present,
        summary.items_rejected
    );
    Ok(Json(summary))
}

struct Target {
    title: String,
    search_query: String,
    anchor: Option<KnownEvent>,
    anchor_context: Option<String>,
}

impl Target {
    fn from_node(row: ContextRow) -> Self {
        Target {
            title: row.title.clone(),
            search_query: format!("{} {}", row.title, row.year),
            anchor_context: Some(row.context.clone()),
            anchor: Some(row.into()),
        }
    }

    fn from_topic(topic: &str, year: Option<&str>) -> Self {
        Target {
            title: topic.to_string(),
            search_query: match year {
                Some(y) => format!("{topic} {y}"),
                None => topic.to_string(),
            },
            anchor: None,
            anchor_context: None,
        }
    }
}

async fn resolve_target(pool: &sqlx::SqlitePool, req: &ExpandRequest) -> Result<Target, AppError> {
    let topic = req
        .topic
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let year_text = req.year.as_deref().map(str::trim).filter(|y| !y.is_empty());

    if req.replace {
        let topic = topic
            .ok_or_else(|| AppError::BadRequest("'replace' needs a 'topic' to research.".into()))?;
        return Ok(Target::from_topic(topic, year_text));
    }

    if let Some(id) = req.anchor_id.as_deref() {
        let node = db::find_node_by_id(pool, id)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("No event with id '{id}' in the graph.")))?;
        return Ok(Target::from_node(node));
    }

    let topic =
        topic.ok_or_else(|| AppError::BadRequest("Send either 'anchor_id' or 'topic'.".into()))?;
    let year: Option<i32> = year_text.and_then(|y| y.parse().ok());

    Ok(match db::find_node_by_title(pool, topic, year).await? {
        Some(node) => Target::from_node(node),
        None => Target::from_topic(topic, year_text),
    })
}

async fn build_existing_context(
    pool: &sqlx::SqlitePool,
    anchor: Option<&KnownEvent>,
) -> Result<(String, Vec<KnownEvent>), AppError> {
    let mut known: Vec<KnownEvent> = Vec::new();
    let mut sections: Vec<String> = Vec::new();

    if let Some(anchor) = anchor {
        known.push(anchor.clone());

        let linked = db::linked_nodes(pool, &anchor.id, LINKED_LIMIT).await?;
        if !linked.is_empty() {
            let body = linked
                .iter()
                .map(|row| {
                    format!(
                        "- '{}' ({})\n  Historical Context: {}",
                        row.title, row.year, row.context
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            sections.push(format!("ALREADY LINKED TO THE ANCHOR EVENT:\n{body}"));
        }
        known.extend(linked.into_iter().map(KnownEvent::from));
    }

    let fetch_limit = (OTHERS_LIMIT + known.len()) as i64;
    let others = db::nodes_near_year(pool, anchor.map(|a| a.year), fetch_limit).await?;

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
            .collect::<Vec<_>>()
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
