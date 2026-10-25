use std::collections::HashSet;

use serde::Deserialize;

use his::chain::{GraphFixture, LinkFixture};
use his::events::{Category, CausalEdge, EventNode, LinkType};

#[derive(Debug, Clone, Deserialize)]
pub struct LlmEvent {
    pub title: String,
    pub year: i32,
    pub category: Category,
    pub context: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LlmRelated {
    pub title: String,
    pub year: i32,
    pub category: Category,
    pub context: String,
    pub link_type: LinkType,
    pub description: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LlmExpansion {
    pub anchor: LlmEvent,
    #[serde(default)]
    pub causes: Vec<LlmRelated>,
    #[serde(default)]
    pub consequences: Vec<LlmRelated>,
}

#[derive(Debug, Clone)]
pub struct KnownEvent {
    pub id: String,
    pub title: String,
    pub year: i32,
}

#[derive(Debug, Default)]
pub struct ExpansionReport {
    pub rejected: Vec<String>,
}

pub fn title_key(title: &str) -> String {
    let mut key = String::new();
    let mut last_was_dash = true;

    for ch in title.chars() {
        if ch.is_alphanumeric() {
            key.extend(ch.to_lowercase());
            last_was_dash = false;
        } else if !last_was_dash {
            key.push('-');
            last_was_dash = true;
        }
    }

    key.trim_end_matches('-').to_string()
}

pub fn slugify(title: &str, year: i32) -> String {
    let key = title_key(title);
    let key = if key.is_empty() {
        "event".to_string()
    } else {
        key
    };

    if year < 0 {
        format!("{key}-{}bce", year.unsigned_abs())
    } else {
        format!("{key}-{year}")
    }
}

fn find_known<'a>(existing: &'a [KnownEvent], title: &str) -> Option<&'a KnownEvent> {
    let key = title_key(title);
    existing.iter().find(|known| title_key(&known.title) == key)
}

#[derive(Clone, Copy)]
enum Side {
    Cause,
    Consequence,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Cause => "cause",
            Side::Consequence => "consequence",
        }
    }
}

impl LlmExpansion {
    pub fn title_keys(&self) -> Vec<String> {
        let titles = std::iter::once(self.anchor.title.as_str())
            .chain(self.causes.iter().map(|item| item.title.as_str()))
            .chain(self.consequences.iter().map(|item| item.title.as_str()));

        let mut keys: Vec<String> = Vec::new();
        for title in titles {
            let key = title_key(title);
            if !key.is_empty() && !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    pub fn into_fixture(
        self,
        anchor: Option<&KnownEvent>,
        existing: &[KnownEvent],
    ) -> (GraphFixture, ExpansionReport) {
        let mut report = ExpansionReport::default();
        let mut events: Vec<EventNode> = Vec::new();
        let mut links: Vec<LinkFixture> = Vec::new();

        let LlmExpansion {
            anchor: model_anchor,
            causes,
            consequences,
        } = self;

        let (anchor_id, anchor_title, anchor_year) = match anchor {
            Some(stored) => (stored.id.clone(), stored.title.clone(), stored.year),
            None => {
                if title_key(&model_anchor.title).is_empty() {
                    report
                        .rejected
                        .push("anchor: the model left its title empty".to_string());
                    return (GraphFixture { events, links }, report);
                }

                match find_known(existing, &model_anchor.title) {
                    Some(known) => (known.id.clone(), known.title.clone(), known.year),
                    None => {
                        let id = slugify(&model_anchor.title, model_anchor.year);
                        let title = model_anchor.title.trim().to_string();
                        events.push(EventNode {
                            id: id.clone(),
                            title: title.clone(),
                            year: model_anchor.year,
                            category: model_anchor.category,
                            context: model_anchor.context,
                        });
                        (id, title, model_anchor.year)
                    }
                }
            }
        };
        let anchor_key = title_key(&anchor_title);

        let mut seen: HashSet<String> = HashSet::from([anchor_key.clone()]);

        let items = causes.into_iter().map(|item| (Side::Cause, item)).chain(
            consequences
                .into_iter()
                .map(|item| (Side::Consequence, item)),
        );

        for (side, item) in items {
            let title = item.title.trim().to_string();
            let label = format!("{} '{}' ({})", side.name(), title, item.year);

            if title_key(&title).is_empty() {
                report.rejected.push(format!("{label}: empty title"));
                continue;
            }
            if title_key(&title) == anchor_key {
                report
                    .rejected
                    .push(format!("{label}: is the anchor itself"));
                continue;
            }

            let (id, year, is_new) = match find_known(existing, &title) {
                Some(known) => (known.id.clone(), known.year, false),
                None => (slugify(&title, item.year), item.year, true),
            };

            let in_order = match side {
                Side::Cause => year <= anchor_year,
                Side::Consequence => year >= anchor_year,
            };
            if !in_order {
                let relation = match side {
                    Side::Cause => "comes after",
                    Side::Consequence => "comes before",
                };
                report.rejected.push(format!(
                    "{label}: {relation} the anchor ({year} vs {anchor_year})"
                ));
                continue;
            }

            if !seen.insert(title_key(&title)) {
                report.rejected.push(format!("{label}: listed twice"));
                continue;
            }

            if is_new {
                events.push(EventNode {
                    id: id.clone(),
                    title,
                    year,
                    category: item.category,
                    context: item.context,
                });
            }

            let edge = CausalEdge {
                link_type: item.link_type,
                description: item.description,
                weight: item.weight.clamp(0.0, 1.0),
            };
            let (from, to) = match side {
                Side::Cause => (id, anchor_id.clone()),
                Side::Consequence => (anchor_id.clone(), id),
            };
            links.push(LinkFixture { from, to, edge });
        }

        (GraphFixture { events, links }, report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn expansion(
        anchor_title: &str,
        anchor_year: i32,
        causes: Vec<LlmRelated>,
        consequences: Vec<LlmRelated>,
    ) -> LlmExpansion {
        LlmExpansion {
            anchor: LlmEvent {
                title: anchor_title.into(),
                year: anchor_year,
                category: Category::Political,
                context: "anchor context".into(),
            },
            causes,
            consequences,
        }
    }

    fn known(id: &str, title: &str, year: i32) -> KnownEvent {
        KnownEvent {
            id: id.into(),
            title: title.into(),
            year,
        }
    }

    fn pairs(fx: &GraphFixture) -> Vec<(&str, &str)> {
        fx.links
            .iter()
            .map(|l| (l.from.as_str(), l.to.as_str()))
            .collect()
    }

    #[test]
    fn slugify_is_readable_and_deterministic() {
        assert_eq!(
            slugify("Treaty of Versailles (Germany)", 1919),
            "treaty-of-versailles-germany-1919"
        );
        assert_eq!(
            slugify("  Wall Street Crash!! ", 1929),
            "wall-street-crash-1929"
        );
        assert_eq!(
            slugify("Peloponnesian War", -431),
            "peloponnesian-war-431bce"
        );
        assert_eq!(slugify("???", 5), "event-5");
    }

    #[test]
    fn seeding_creates_the_anchor_and_points_every_link_at_it() {
        let exp = expansion(
            "Russian Revolution",
            1917,
            vec![related("World War I", 1914)],
            vec![related("Russian Civil War", 1918)],
        );

        let (fx, report) = exp.into_fixture(None, &[]);

        assert!(report.rejected.is_empty());
        let ids: Vec<&str> = fx.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "russian-revolution-1917",
                "world-war-i-1914",
                "russian-civil-war-1918"
            ]
        );
        assert_eq!(
            pairs(&fx),
            [
                ("world-war-i-1914", "russian-revolution-1917"),
                ("russian-revolution-1917", "russian-civil-war-1918"),
            ]
        );
    }

    #[test]
    fn expanding_a_stored_node_never_reinserts_it() {
        let anchor = known(
            "soviet-union-formation-1922",
            "Soviet Union Formation",
            1922,
        );
        let exp = expansion(
            "Formation of the USSR",
            1922,
            vec![related("Treaty of Brest-Litovsk", 1918)],
            vec![],
        );

        let (fx, _) = exp.into_fixture(Some(&anchor), std::slice::from_ref(&anchor));

        assert_eq!(fx.events.len(), 1);
        assert_eq!(fx.events[0].id, "treaty-of-brest-litovsk-1918");
        assert_eq!(
            pairs(&fx),
            [(
                "treaty-of-brest-litovsk-1918",
                "soviet-union-formation-1922"
            )]
        );
    }

    #[test]
    fn the_log_failure_cannot_happen_every_link_touches_the_anchor() {
        let anchor = known(
            "soviet-union-formation-1922",
            "Soviet Union Formation",
            1922,
        );
        let causes = [
            "Treaty of Brest-Litovsk",
            "Russian Constituent Assembly",
            "Red Terror",
            "New Economic Policy",
        ]
        .iter()
        .enumerate()
        .map(|(i, t)| related(t, 1918 + i as i32))
        .collect();

        let (fx, report) = expansion("x", 1922, causes, vec![])
            .into_fixture(Some(&anchor), std::slice::from_ref(&anchor));

        assert!(report.rejected.is_empty());
        assert_eq!(fx.events.len(), 4);
        assert_eq!(fx.links.len(), 4);
        assert!(
            fx.links
                .iter()
                .all(|l| l.to == "soviet-union-formation-1922")
        );
    }

    #[test]
    fn items_matching_a_shown_node_link_to_it_instead_of_duplicating() {
        let anchor = known("october-revolution-1917", "October Revolution", 1917);
        let existing = vec![
            anchor.clone(),
            known("russian-civil-war-1918", "Russian Civil War", 1918),
        ];
        let exp = expansion("x", 1917, vec![], vec![related("russian civil-war", 1919)]);

        let (fx, _) = exp.into_fixture(Some(&anchor), &existing);

        assert!(fx.events.is_empty(), "the matched node already exists");
        assert_eq!(
            pairs(&fx),
            [("october-revolution-1917", "russian-civil-war-1918")]
        );
    }

    #[test]
    fn a_new_topic_whose_anchor_is_already_stored_reuses_that_node() {
        let existing = vec![known("russian-revolution-1917", "Russian Revolution", 1917)];
        let exp = expansion(
            "Russian Revolution",
            1917,
            vec![],
            vec![related("Red Terror", 1918)],
        );

        let (fx, _) = exp.into_fixture(None, &existing);

        assert_eq!(fx.events.len(), 1, "only Red Terror is new");
        assert_eq!(pairs(&fx), [("russian-revolution-1917", "red-terror-1918")]);
    }

    #[test]
    fn bad_items_are_rejected_with_a_reason() {
        let anchor = known("anchor-1900", "Anchor", 1900);
        let exp = expansion(
            "Anchor",
            1900,
            vec![
                related("Anchor", 1900),
                related("Late Cause", 1950),
                related("Fine Cause", 1890),
                related("fine cause", 1890),
                related("   ", 1890),
            ],
            vec![
                related("Early Consequence", 1850),
                related("Fine Cause", 1890),
            ],
        );

        let (fx, report) = exp.into_fixture(Some(&anchor), std::slice::from_ref(&anchor));

        assert_eq!(pairs(&fx), [("fine-cause-1890", "anchor-1900")]);
        assert_eq!(report.rejected.len(), 6);
        for reason in [
            "anchor itself",
            "comes after",
            "listed twice",
            "empty title",
            "comes before",
        ] {
            assert!(
                report.rejected.iter().any(|r| r.contains(reason)),
                "missing: {reason}"
            );
        }
    }

    #[test]
    fn same_year_items_are_allowed_on_both_sides() {
        let anchor = known("anchor-1900", "Anchor", 1900);
        let exp = expansion(
            "Anchor",
            1900,
            vec![related("Cause", 1900)],
            vec![related("Effect", 1900)],
        );

        let (fx, report) = exp.into_fixture(Some(&anchor), std::slice::from_ref(&anchor));

        assert!(report.rejected.is_empty());
        assert_eq!(fx.links.len(), 2);
    }

    #[test]
    fn weights_are_clamped_into_range() {
        let mut heavy = related("Cause", 1890);
        heavy.weight = 7.0;
        let mut negative = related("Effect", 1910);
        negative.weight = -2.0;
        let anchor = known("anchor-1900", "Anchor", 1900);

        let (fx, _) =
            expansion("Anchor", 1900, vec![heavy], vec![negative]).into_fixture(Some(&anchor), &[]);

        assert_eq!(fx.links[0].edge.weight, 1.0);
        assert_eq!(fx.links[1].edge.weight, 0.0);
    }

    #[test]
    fn seeding_with_an_empty_anchor_title_produces_nothing() {
        let exp = expansion("  ", 1917, vec![related("Cause", 1900)], vec![]);

        let (fx, report) = exp.into_fixture(None, &[]);

        assert!(fx.events.is_empty() && fx.links.is_empty());
        assert_eq!(report.rejected.len(), 1);
    }

    #[test]
    fn same_title_with_different_years_is_listed_twice() {
        let anchor = known("anchor-1920", "Anchor", 1920);
        let exp = expansion(
            "Anchor",
            1920,
            vec![related("Red Terror", 1918), related("Red Terror", 1919)],
            vec![],
        );

        let (fx, report) = exp.into_fixture(Some(&anchor), &[]);

        assert_eq!(fx.events.len(), 1, "one event, not one per guessed year");
        assert_eq!(fx.links.len(), 1);
        assert_eq!(report.rejected.len(), 1);
        assert!(
            report.rejected[0].contains("listed twice"),
            "{:?}",
            report.rejected
        );
    }

    #[test]
    fn slugify_survives_the_smallest_year() {
        assert_eq!(slugify("x", i32::MIN), "x-2147483648bce");
    }

    #[test]
    fn title_keys_cover_every_title_once_and_skip_empty_ones() {
        let exp = expansion(
            "Russian Revolution",
            1917,
            vec![related("World War I", 1914), related("  ", 1900)],
            vec![related("world war i", 1918), related("Red Terror", 1918)],
        );

        assert_eq!(
            exp.title_keys(),
            ["russian-revolution", "world-war-i", "red-terror"]
        );
    }

    #[test]
    fn a_stored_event_is_reused_whatever_year_the_model_guesses() {
        let anchor = known("anchor-1920", "Anchor", 1920);
        let existing = vec![anchor.clone(), known("red-terror-1918", "Red Terror", 1918)];
        let exp = expansion("Anchor", 1920, vec![related("Red Terror", 1919)], vec![]);

        let (fx, report) = exp.into_fixture(Some(&anchor), &existing);

        assert!(report.rejected.is_empty());
        assert!(fx.events.is_empty(), "no second Red Terror node");
        assert_eq!(pairs(&fx), [("red-terror-1918", "anchor-1920")]);
    }
}
