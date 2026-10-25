use std::collections::HashSet;

use axum::{Json, extract::State, http::StatusCode};
use his::chain::GraphFixture;

use crate::AppState;
use crate::api_models::{ExpandRequest, ExpandSummary};
use crate::db::{self, ContextRow};
use crate::error::AppError;
use crate::expansion::{KnownEvent, LlmExpansion, title_key};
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

    let (existing_context, mut existing) = if payload.replace {
        (
            "No existing events in the graph yet.".to_string(),
            Vec::new(),
        )
    } else {
        build_existing_context(&app.pool, anchor, target.year).await?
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

    if !payload.replace {
        let found = resolve_stored_matches(&app.pool, &expansion, &mut existing).await?;
        if found > 0 {
            println!("{found} titles matched stored events outside the prompt window.");
        }
    }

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
    year: Option<i32>,
    anchor: Option<KnownEvent>,
    anchor_context: Option<String>,
}

impl Target {
    fn from_node(row: ContextRow) -> Self {
        Target {
            title: row.title.clone(),
            search_query: format!("{} {}", row.title, row.year),
            year: Some(row.year),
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
            year: year.and_then(|y| y.parse().ok()),
            anchor: None,
            anchor_context: None,
        }
    }
}

async fn resolve_stored_matches(
    pool: &sqlx::SqlitePool,
    expansion: &LlmExpansion,
    existing: &mut Vec<KnownEvent>,
) -> Result<usize, AppError> {
    let mut added = 0;
    for key in expansion.title_keys() {
        if existing.iter().any(|known| title_key(&known.title) == key) {
            continue;
        }
        if let Some(found) = db::find_by_title_key(pool, &key).await? {
            existing.push(found);
            added += 1;
        }
    }
    Ok(added)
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
    year: Option<i32>,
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
    let centre = anchor.map(|a| a.year).or(year);
    let others = db::nodes_near_year(pool, centre, fetch_limit).await?;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_pool;
    use crate::expansion::{LlmEvent, LlmRelated};
    use his::events::{Category, EventNode, LinkType};

    fn event(id: &str, title: &str, year: i32) -> EventNode {
        EventNode {
            id: id.into(),
            title: title.into(),
            year,
            category: Category::Political,
            context: format!("about {title}"),
        }
    }

    async fn seed(pool: &sqlx::SqlitePool) {
        let mut events: Vec<EventNode> = (0..200)
            .map(|i| event(&format!("event-{i}"), &format!("Event {i}"), 1000 + i * 5))
            .collect();
        events.push(event("treaty-of-faraway-100", "Treaty of Faraway", 100));
        events.push(event("anchor-event-1500", "Anchor Event", 1500));

        let fixture = GraphFixture {
            events,
            links: vec![],
        };
        db::save_expansion(pool, &fixture, false).await.unwrap();
    }

    fn related(title: &str, year: i32) -> LlmRelated {
        LlmRelated {
            title: title.into(),
            year,
            category: Category::Political,
            context: "context".into(),
            link_type: LinkType::DirectCause,
            description: "because".into(),
            weight: 0.5,
        }
    }

    fn expansion(anchor_title: &str, anchor_year: i32, causes: Vec<LlmRelated>) -> LlmExpansion {
        LlmExpansion {
            anchor: LlmEvent {
                title: anchor_title.into(),
                year: anchor_year,
                category: Category::Political,
                context: "anchor context".into(),
            },
            causes,
            consequences: vec![],
        }
    }

    async fn stored_anchor(pool: &sqlx::SqlitePool) -> KnownEvent {
        db::find_node_by_id(pool, "anchor-event-1500")
            .await
            .unwrap()
            .expect("seeded")
            .into()
    }

    #[tokio::test]
    async fn the_prompt_window_is_only_a_slice_of_the_graph() {
        let pool = test_pool().await;
        seed(&pool).await;
        let anchor = stored_anchor(&pool).await;

        let (_, known) = build_existing_context(&pool, Some(&anchor), None)
            .await
            .unwrap();

        assert!(known.len() <= 1 + LINKED_LIMIT as usize + OTHERS_LIMIT);
        assert!(
            !known.iter().any(|k| k.id == "treaty-of-faraway-100"),
            "202 events are stored but the window holds far fewer"
        );
    }

    #[tokio::test]
    async fn a_stored_event_outside_the_window_is_reused_not_duplicated() {
        let pool = test_pool().await;
        seed(&pool).await;
        let anchor = stored_anchor(&pool).await;
        let (_, mut known) = build_existing_context(&pool, Some(&anchor), None)
            .await
            .unwrap();
        let exp = expansion(
            "Anchor Event",
            1500,
            vec![related("treaty of faraway", 105)],
        );

        let (without_lookup, _) = exp.clone().into_fixture(Some(&anchor), &known);
        assert_eq!(
            without_lookup.events.len(),
            1,
            "the bug: a second Treaty of Faraway node"
        );

        let found = resolve_stored_matches(&pool, &exp, &mut known)
            .await
            .unwrap();
        assert_eq!(found, 1);

        let (fixture, report) = exp.into_fixture(Some(&anchor), &known);
        assert!(report.rejected.is_empty(), "{:?}", report.rejected);
        assert!(fixture.events.is_empty(), "no duplicate node");
        assert_eq!(fixture.links.len(), 1);
        assert_eq!(fixture.links[0].from, "treaty-of-faraway-100");
        assert_eq!(fixture.links[0].to, "anchor-event-1500");
    }

    #[tokio::test]
    async fn titles_already_in_the_window_or_not_stored_are_left_alone() {
        let pool = test_pool().await;
        seed(&pool).await;
        let anchor = stored_anchor(&pool).await;
        let (_, mut known) = build_existing_context(&pool, Some(&anchor), None)
            .await
            .unwrap();
        let before = known.len();
        let exp = expansion(
            "Anchor Event",
            1500,
            vec![related("Event 100", 1500), related("Never Stored", 1400)],
        );

        let found = resolve_stored_matches(&pool, &exp, &mut known)
            .await
            .unwrap();

        assert_eq!(found, 0);
        assert_eq!(known.len(), before);
    }

    #[tokio::test]
    async fn a_new_topic_finds_its_own_anchor_wherever_it_is_stored() {
        let pool = test_pool().await;
        seed(&pool).await;
        let (_, mut known) = build_existing_context(&pool, None, None).await.unwrap();
        assert!(!known.iter().any(|k| k.id == "event-190"));
        let exp = expansion("event 190", 1951, vec![related("Brand New Cause", 1940)]);

        resolve_stored_matches(&pool, &exp, &mut known)
            .await
            .unwrap();
        let (fixture, report) = exp.into_fixture(None, &known);

        assert!(report.rejected.is_empty(), "{:?}", report.rejected);
        let new_ids: Vec<&str> = fixture.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            new_ids,
            ["brand-new-cause-1940"],
            "the anchor is not re-inserted"
        );
        assert_eq!(fixture.links[0].from, "brand-new-cause-1940");
        assert_eq!(fixture.links[0].to, "event-190");
    }

    #[tokio::test]
    async fn the_year_of_a_new_topic_steers_the_window() {
        let pool = test_pool().await;
        seed(&pool).await;

        let (_, without) = build_existing_context(&pool, None, None).await.unwrap();
        let (_, with) = build_existing_context(&pool, None, Some(1500))
            .await
            .unwrap();

        assert!(
            without.iter().any(|k| k.id == "treaty-of-faraway-100"),
            "no year: the earliest events"
        );
        assert!(
            !with.iter().any(|k| k.id == "treaty-of-faraway-100"),
            "year 1500: the events near 1500"
        );
        assert!(with.iter().all(|k| (k.year - 1500).abs() <= 150));
    }
}
