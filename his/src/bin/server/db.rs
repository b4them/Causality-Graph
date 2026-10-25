use his::chain::{GraphFixture, LinkFixture};
use his::events::{Category, CausalEdge, EventNode, LinkType};
use sqlx::SqlitePool;

use crate::error::AppError;
use crate::expansion::KnownEvent;

pub async fn init_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "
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
        ",
    )
    .execute(pool)
    .await?;

    Ok(())
}

#[derive(sqlx::FromRow)]
pub struct ContextRow {
    pub id: String,
    pub title: String,
    pub year: i32,
    pub context: String,
}

#[derive(sqlx::FromRow)]
pub struct NodeRow {
    pub id: String,
    pub title: String,
    pub year: i32,
}

impl From<ContextRow> for KnownEvent {
    fn from(row: ContextRow) -> Self {
        KnownEvent {
            id: row.id,
            title: row.title,
            year: row.year,
        }
    }
}

impl From<NodeRow> for KnownEvent {
    fn from(row: NodeRow) -> Self {
        KnownEvent {
            id: row.id,
            title: row.title,
            year: row.year,
        }
    }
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

pub async fn load_graph(pool: &SqlitePool) -> Result<GraphFixture, AppError> {
    let event_rows =
        sqlx::query_as::<_, EventRow>("SELECT id, title, year, category, context FROM events")
            .fetch_all(pool)
            .await?;

    let link_rows = sqlx::query_as::<_, LinkRow>(
        "SELECT from_id, to_id, link_type, description, weight FROM links",
    )
    .fetch_all(pool)
    .await?;

    let events = event_rows
        .into_iter()
        .map(EventNode::try_from)
        .collect::<Result<Vec<_>, _>>()?;

    let links = link_rows
        .into_iter()
        .map(LinkFixture::try_from)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(GraphFixture { events, links })
}

pub async fn find_node_by_id(pool: &SqlitePool, id: &str) -> Result<Option<ContextRow>, AppError> {
    let row =
        sqlx::query_as::<_, ContextRow>("SELECT id, title, year, context FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

pub async fn find_node_by_title(
    pool: &SqlitePool,
    title: &str,
    year: Option<i32>,
) -> Result<Option<ContextRow>, AppError> {
    let row = sqlx::query_as::<_, ContextRow>(
        "SELECT id, title, year, context FROM events WHERE title = ? AND (? IS NULL OR year = ?) LIMIT 1",
    )
    .bind(title)
    .bind(year)
    .bind(year)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn linked_nodes(
    pool: &SqlitePool,
    id: &str,
    limit: i64,
) -> Result<Vec<ContextRow>, AppError> {
    let rows = sqlx::query_as::<_, ContextRow>(
        "SELECT DISTINCT e.id, e.title, e.year, e.context
         FROM events e
         JOIN links l ON e.id = l.from_id OR e.id = l.to_id
         WHERE (l.from_id = ? OR l.to_id = ?) AND e.id != ?
         LIMIT ?",
    )
    .bind(id)
    .bind(id)
    .bind(id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn nodes_near_year(
    pool: &SqlitePool,
    year: Option<i32>,
    limit: i64,
) -> Result<Vec<NodeRow>, AppError> {
    let rows = match year {
        Some(year) => {
            sqlx::query_as::<_, NodeRow>(
                "SELECT id, title, year FROM events ORDER BY ABS(year - ?), year LIMIT ?",
            )
            .bind(year)
            .bind(limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, NodeRow>("SELECT id, title, year FROM events ORDER BY year LIMIT ?")
                .bind(limit)
                .fetch_all(pool)
                .await?
        }
    };
    Ok(rows)
}

pub struct WriteCounts {
    pub events_added: u64,
    pub links_added: u64,
    pub links_already_present: u64,
}

pub async fn save_expansion(
    pool: &SqlitePool,
    fixture: &GraphFixture,
    replace: bool,
) -> Result<WriteCounts, AppError> {
    let mut tx = pool.begin().await?;

    if replace {
        sqlx::query("DELETE FROM links").execute(&mut *tx).await?;
        sqlx::query("DELETE FROM events").execute(&mut *tx).await?;
    }

    let mut events_added = 0;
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

    let mut links_added = 0;
    let mut links_already_present = 0;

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

    Ok(WriteCounts {
        events_added,
        links_added,
        links_already_present,
    })
}

pub async fn clear(pool: &SqlitePool) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM links").execute(&mut *tx).await?;
    sqlx::query("DELETE FROM events").execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
