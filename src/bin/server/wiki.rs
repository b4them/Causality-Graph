use std::time::Duration;

use crate::AppState;
use crate::api_models::{WikiResponse, WikiSearchResponse};
use crate::error::AppError;
use crate::expansion::title_key;

const WIKI_TIMEOUT: Duration = Duration::from_secs(15);

const MAX_EXTRACT_CHARS: usize = 6000;

async fn search(app: &AppState, search_query: &str) -> Result<Vec<String>, AppError> {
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

pub async fn find_article(
    app: &AppState,
    wanted_title: &str,
    search_query: &str,
    is_stored_node: bool,
) -> Result<Option<String>, AppError> {
    let hits = search(app, search_query).await?;

    if let Some(title) = choose_article(&hits, wanted_title) {
        return Ok(Some(title.to_string()));
    }

    if is_stored_node {
        println!(
            "No Wikipedia article clearly about '{wanted_title}' (top hits: {hits:?}); using the stored description instead."
        );
        return Ok(None);
    }

    match hits.into_iter().next() {
        Some(top) => Ok(Some(top)),
        None => Err(AppError::NotFound(format!(
            "Wikipedia found no articles matching '{search_query}'."
        ))),
    }
}

pub async fn fetch_extract(app: &AppState, title: &str) -> Result<String, AppError> {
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

    let page =
        data.query.pages.into_iter().next().ok_or_else(|| {
            AppError::NotFound(format!("Wikipedia returned no page for '{title}'."))
        })?;

    if page.extract.trim().is_empty() {
        return Err(AppError::NotFound(format!(
            "Wikipedia article '{title}' has no text extract."
        )));
    }

    Ok(truncate_text(&page.extract, MAX_EXTRACT_CHARS).to_string())
}

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "at", "by", "during", "for", "from", "in", "into", "of", "on", "or", "the",
    "to", "with",
];

const MIN_RELEVANCE: f64 = 0.5;

fn same_wikipedia_title(a: &str, b: &str) -> bool {
    fn normalize(title: &str) -> String {
        let title = title.trim().replace('_', " ");
        let mut chars = title.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        }
    }
    normalize(a) == normalize(b)
}

const NUMERALS: &[&str] = &[
    "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv", "xv",
    "xvi", "xvii", "xviii", "xix", "xx",
];

fn is_numeral(word: &str) -> bool {
    NUMERALS.contains(&word)
}

fn significant_words(title: &str) -> Vec<String> {
    title_key(title)
        .split('-')
        .filter(|word| !STOPWORDS.contains(word))
        .filter(|word| word.chars().count() > 1 || is_numeral(word))
        .map(String::from)
        .collect()
}

fn words_match(a: &str, b: &str) -> bool {
    if is_numeral(a) || is_numeral(b) {
        return a == b;
    }
    a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

fn relevance(wanted: &str, candidate: &str) -> f64 {
    let wanted = significant_words(wanted);
    if wanted.is_empty() {
        return 0.0;
    }
    let candidate = significant_words(candidate);

    let numerals_present = wanted
        .iter()
        .filter(|w| is_numeral(w))
        .all(|w| candidate.contains(w));
    if !numerals_present {
        return 0.0;
    }

    let found = wanted
        .iter()
        .filter(|w| candidate.iter().any(|c| words_match(w, c)))
        .count();

    found as f64 / wanted.len() as f64
}

fn choose_article<'a>(hits: &'a [String], wanted: &str) -> Option<&'a str> {
    hits.iter()
        .find(|hit| same_wikipedia_title(hit, wanted))
        .or_else(|| {
            hits.iter()
                .find(|hit| relevance(wanted, hit) >= MIN_RELEVANCE)
        })
        .map(String::as_str)
}

fn truncate_text(text: &str, max_chars: usize) -> &str {
    let text = text.trim();

    let Some((cut, _)) = text.char_indices().nth(max_chars) else {
        return text;
    };
    let head = &text[..cut];

    let boundary = head
        .rfind("\n\n")
        .or_else(|| head.rfind(". ").map(|i| i + 1));

    match boundary {
        Some(end) if end >= cut / 2 => head[..end].trim_end(),
        _ => head,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn exact_wikipedia_title_beats_the_top_hit() {
        let hits = titles(&[
            "Pogroms during the Russian Civil War",
            "Russian Civil War",
            "Red Army",
        ]);

        assert_eq!(
            choose_article(&hits, "Russian Civil War"),
            Some("Russian Civil War")
        );
        assert_eq!(
            choose_article(&hits, "russian Civil War"),
            Some("Russian Civil War"),
            "first letter is case-insensitive"
        );
    }

    #[test]
    fn otherwise_the_first_relevant_hit_wins() {
        let hits = titles(&["Russian Provisional Government", "Provisional government"]);
        assert_eq!(
            choose_article(&hits, "Provisional Government"),
            Some("Russian Provisional Government")
        );

        let hits = titles(&[
            "Treaty on the Creation of the Union of Soviet Socialist Republics",
            "Soviet Union",
        ]);
        assert_eq!(
            choose_article(&hits, "Soviet Union Formation"),
            Some("Treaty on the Creation of the Union of Soviet Socialist Republics")
        );
    }

    #[test]
    fn irrelevant_hits_from_the_log_are_refused() {
        assert_eq!(
            choose_article(
                &titles(&["Secession", "Secession in the United States"]),
                "Central Powers' Demand for Secession"
            ),
            None
        );
        assert_eq!(
            choose_article(
                &titles(&["List of wars involving Russia"]),
                "Territorial Reduction of the Russian State"
            ),
            None
        );
        assert_eq!(choose_article(&[], "Anything"), None);
    }

    #[test]
    fn relevance_ignores_stopwords_and_shares_stems() {
        assert_eq!(
            relevance("Fall of the Roman Republic", "Roman Republic"),
            2.0 / 3.0
        );
        assert_eq!(relevance("Russian Revolution", "Russia"), 0.5);
        assert_eq!(
            relevance("of the", "Anything"),
            0.0,
            "a title with no real words matches nothing"
        );
    }

    #[test]
    fn roman_numerals_must_match_exactly() {
        assert_eq!(
            choose_article(&titles(&["World War II"]), "World War I"),
            None
        );
        assert_eq!(
            choose_article(&titles(&["World War I"]), "World War II"),
            None
        );
        assert_eq!(
            choose_article(&titles(&["World War I"]), "World War I"),
            Some("World War I")
        );
        assert_eq!(
            choose_article(
                &titles(&["World War II", "Russia in World War I"]),
                "World War I"
            ),
            Some("Russia in World War I")
        );
    }

    #[test]
    fn apostrophe_leftovers_are_not_words_but_numerals_are() {
        assert_eq!(significant_words("Germany's Defeat"), ["germany", "defeat"]);
        assert_eq!(significant_words("World War I"), ["world", "war", "i"]);
    }

    #[test]
    fn short_text_is_returned_unchanged() {
        assert_eq!(truncate_text("  Short text.  ", 100), "Short text.");
    }

    #[test]
    fn long_text_is_cut_at_a_paragraph_or_sentence_end() {
        let text = "First paragraph here.\n\nSecond paragraph that runs on and on and on.";
        assert_eq!(truncate_text(text, 40), "First paragraph here.");

        let text = "One sentence. Two sentence. Three sentence goes on";
        assert_eq!(truncate_text(text, 35), "One sentence. Two sentence.");
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        assert_eq!(truncate_text("éééééééééé", 5), "ééééé");
    }
}
