use his::chain::{GraphFixture, LinkFixture};
use his::events::{Category, CausalEdge, EventNode, LinkType};
use sqlx::SqlitePool;

use crate::error::AppError;
use crate::expansion::{KnownEvent, title_key};

pub async fn init_schema(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "
        CREATE TABLE IF NOT EXISTS events (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            year INTEGER NOT NULL,
            category TEXT NOT NULL,
            context TEXT NOT NULL,
            title_key TEXT NOT NULL DEFAULT ''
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

    let has_title_key = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM pragma_table_info('events') WHERE name = 'title_key'",
    )
    .fetch_one(pool)
    .await?;
    if has_title_key == 0 {
        sqlx::query("ALTER TABLE events ADD COLUMN title_key TEXT NOT NULL DEFAULT ''")
            .execute(pool)
            .await?;
    }

    sqlx::query(
        "
        CREATE INDEX IF NOT EXISTS idx_events_title_key ON events(title_key);
        CREATE INDEX IF NOT EXISTS idx_links_to ON links(to_id);
        ",
    )
    .execute(pool)
    .await?;

    backfill_title_keys(pool).await
}

async fn backfill_title_keys(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let rows =
        sqlx::query_as::<_, (String, String)>("SELECT id, title FROM events WHERE title_key = ''")
            .fetch_all(pool)
            .await?;
    if rows.is_empty() {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    for (id, title) in rows {
        sqlx::query("UPDATE events SET title_key = ? WHERE id = ?")
            .bind(title_key(&title))
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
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
    let key = title_key(title);
    if key.is_empty() {
        return Ok(None);
    }

    let row = sqlx::query_as::<_, ContextRow>(
        "SELECT id, title, year, context FROM events
         WHERE title_key = ? AND (? IS NULL OR year = ?)
         ORDER BY year, id LIMIT 1",
    )
    .bind(key)
    .bind(year)
    .bind(year)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn find_by_title_key(
    pool: &SqlitePool,
    key: &str,
) -> Result<Option<KnownEvent>, AppError> {
    if key.is_empty() {
        return Ok(None);
    }

    let row = sqlx::query_as::<_, NodeRow>(
        "SELECT id, title, year FROM events WHERE title_key = ? ORDER BY year, id LIMIT 1",
    )
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(KnownEvent::from))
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
            "INSERT OR IGNORE INTO events (id, title, year, category, context, title_key) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&event.id)
        .bind(&event.title)
        .bind(event.year)
        .bind(event.category.as_str())
        .bind(&event.context)
        .bind(title_key(&event.title))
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

#[cfg(test)]
pub(crate) async fn memory_pool() -> SqlitePool {
    sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect("sqlite::memory:")
        .await
        .expect("open in-memory database")
}

#[cfg(test)]
pub(crate) async fn test_pool() -> SqlitePool {
    let pool = memory_pool().await;
    init_schema(&pool).await.expect("create schema");
    pool
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, title: &str, year: i32) -> EventNode {
        EventNode {
            id: id.into(),
            title: title.into(),
            year,
            category: Category::Political,
            context: format!("about {title}"),
        }
    }

    fn link(from: &str, to: &str) -> LinkFixture {
        LinkFixture {
            from: from.into(),
            to: to.into(),
            edge: CausalEdge {
                link_type: LinkType::Catalyst,
                description: "because".into(),
                weight: 0.7,
            },
        }
    }

    async fn count(pool: &SqlitePool, table: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_saved_graph_loads_back_unchanged() {
        let pool = test_pool().await;
        let fixture = GraphFixture {
            events: vec![
                event("a-1900", "Event A", 1900),
                event("b-1910", "Event B", 1910),
            ],
            links: vec![link("a-1900", "b-1910")],
        };

        let counts = save_expansion(&pool, &fixture, false).await.unwrap();
        assert_eq!(
            (
                counts.events_added,
                counts.links_added,
                counts.links_already_present
            ),
            (2, 1, 0)
        );

        let loaded = load_graph(&pool).await.unwrap();
        let mut ids: Vec<&str> = loaded.events.iter().map(|e| e.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["a-1900", "b-1910"]);

        assert_eq!(loaded.links.len(), 1);
        let l = &loaded.links[0];
        assert_eq!((l.from.as_str(), l.to.as_str()), ("a-1900", "b-1910"));
        assert_eq!(l.edge.link_type, LinkType::Catalyst);
        assert_eq!(l.edge.weight, 0.7);
        assert_eq!(l.edge.description, "because");
    }

    #[tokio::test]
    async fn saving_the_same_expansion_twice_adds_nothing() {
        let pool = test_pool().await;
        let fixture = GraphFixture {
            events: vec![
                event("a-1900", "Event A", 1900),
                event("b-1910", "Event B", 1910),
            ],
            links: vec![link("a-1900", "b-1910")],
        };
        save_expansion(&pool, &fixture, false).await.unwrap();

        let again = save_expansion(&pool, &fixture, false).await.unwrap();

        assert_eq!(
            (
                again.events_added,
                again.links_added,
                again.links_already_present
            ),
            (0, 0, 1)
        );
        assert_eq!(count(&pool, "events").await, 2);
        assert_eq!(count(&pool, "links").await, 1);
    }

    #[tokio::test]
    async fn a_failed_save_rolls_back_everything_it_did() {
        let pool = test_pool().await;
        let bad = GraphFixture {
            events: vec![event("a-1900", "Event A", 1900)],
            links: vec![link("a-1900", "ghost")],
        };

        assert!(save_expansion(&pool, &bad, false).await.is_err());

        assert_eq!(count(&pool, "events").await, 0, "the event was rolled back");
    }

    #[tokio::test]
    async fn a_failed_replace_keeps_the_old_graph() {
        let pool = test_pool().await;
        let old = GraphFixture {
            events: vec![event("old-1900", "Old", 1900)],
            links: vec![],
        };
        save_expansion(&pool, &old, false).await.unwrap();

        let bad = GraphFixture {
            events: vec![event("new-1950", "New", 1950)],
            links: vec![link("new-1950", "ghost")],
        };
        assert!(save_expansion(&pool, &bad, true).await.is_err());

        let loaded = load_graph(&pool).await.unwrap();
        let ids: Vec<&str> = loaded.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["old-1900"], "the delete was rolled back too");
    }

    #[tokio::test]
    async fn replace_swaps_the_whole_graph() {
        let pool = test_pool().await;
        let old = GraphFixture {
            events: vec![event("a-1900", "A", 1900), event("b-1910", "B", 1910)],
            links: vec![link("a-1900", "b-1910")],
        };
        save_expansion(&pool, &old, false).await.unwrap();

        let new = GraphFixture {
            events: vec![event("c-1950", "C", 1950), event("d-1960", "D", 1960)],
            links: vec![link("c-1950", "d-1960")],
        };
        save_expansion(&pool, &new, true).await.unwrap();

        let loaded = load_graph(&pool).await.unwrap();
        let mut ids: Vec<&str> = loaded.events.iter().map(|e| e.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["c-1950", "d-1960"]);
        assert_eq!(count(&pool, "links").await, 1);
    }

    #[tokio::test]
    async fn saved_events_get_a_title_key() {
        let pool = test_pool().await;
        let fixture = GraphFixture {
            events: vec![event("v-1919", "Treaty of Versailles (Germany)", 1919)],
            links: vec![],
        };
        save_expansion(&pool, &fixture, false).await.unwrap();

        let key =
            sqlx::query_scalar::<_, String>("SELECT title_key FROM events WHERE id = 'v-1919'")
                .fetch_one(&pool)
                .await
                .unwrap();

        assert_eq!(key, "treaty-of-versailles-germany");
    }

    #[tokio::test]
    async fn find_by_title_key_searches_the_whole_table() {
        let pool = test_pool().await;
        let mut events: Vec<EventNode> = (0..200)
            .map(|i| event(&format!("event-{i}"), &format!("Event {i}"), 1000 + i * 5))
            .collect();
        events.push(event("treaty-of-faraway-100", "Treaty of Faraway", 100));
        let fixture = GraphFixture {
            events,
            links: vec![],
        };
        save_expansion(&pool, &fixture, false).await.unwrap();

        let found = find_by_title_key(&pool, "treaty-of-faraway").await.unwrap();
        assert_eq!(
            found.map(|k| (k.id, k.year)),
            Some(("treaty-of-faraway-100".to_string(), 100))
        );

        assert!(
            find_by_title_key(&pool, "no-such-event")
                .await
                .unwrap()
                .is_none()
        );
        assert!(find_by_title_key(&pool, "").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn find_node_by_title_ignores_case_and_punctuation() {
        let pool = test_pool().await;
        let fixture = GraphFixture {
            events: vec![event("russian-revolution-1917", "Russian Revolution", 1917)],
            links: vec![],
        };
        save_expansion(&pool, &fixture, false).await.unwrap();

        async fn lookup(pool: &SqlitePool, title: &str, year: Option<i32>) -> Option<String> {
            find_node_by_title(pool, title, year)
                .await
                .unwrap()
                .map(|row| row.id)
        }

        let id = Some("russian-revolution-1917".to_string());
        assert_eq!(lookup(&pool, "russian  REVOLUTION!", None).await, id);
        assert_eq!(lookup(&pool, "Russian Revolution", Some(1917)).await, id);
        assert_eq!(lookup(&pool, "Russian Revolution", Some(1918)).await, None);
        assert_eq!(lookup(&pool, "???", None).await, None);
    }

    #[tokio::test]
    async fn an_old_database_gets_the_column_and_its_keys() {
        let pool = memory_pool().await;
        sqlx::query(
            "
            CREATE TABLE events (id TEXT PRIMARY KEY, title TEXT NOT NULL, year INTEGER NOT NULL,
                                 category TEXT NOT NULL, context TEXT NOT NULL);
            CREATE TABLE links (from_id TEXT NOT NULL, to_id TEXT NOT NULL, link_type TEXT NOT NULL,
                                description TEXT NOT NULL, weight REAL NOT NULL,
                                PRIMARY KEY (from_id, to_id),
                                FOREIGN KEY (from_id) REFERENCES events(id),
                                FOREIGN KEY (to_id) REFERENCES events(id));
            INSERT INTO events VALUES ('russian-revolution-1917', 'Russian Revolution', 1917, 'Political', 'c');
            INSERT INTO events VALUES ('red-terror-1918', 'Red Terror', 1918, 'Political', 'c');
            INSERT INTO links VALUES ('russian-revolution-1917', 'red-terror-1918', 'DirectCause', 'd', 0.5);
            ",
        )
        .execute(&pool)
        .await
        .unwrap();

        init_schema(&pool).await.unwrap();

        let found = find_by_title_key(&pool, "red-terror").await.unwrap();
        assert_eq!(found.map(|k| k.id).as_deref(), Some("red-terror-1918"));
        assert_eq!(count(&pool, "events").await, 2, "old rows survive");
        assert_eq!(count(&pool, "links").await, 1, "old links survive");

        init_schema(&pool).await.unwrap();
        assert_eq!(count(&pool, "events").await, 2);
    }
}
