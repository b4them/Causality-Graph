use his::events::{Category, LinkType};

use crate::AppState;
use crate::api_models::OllamaResponse;
use crate::error::AppError;
use crate::expansion::LlmExpansion;

const ANSWER_TOKEN_BUDGET: usize = 1500;

pub struct PromptParts<'a> {
    pub anchor_title: &'a str,
    pub anchor_year: Option<i32>,
    pub anchor_context: Option<&'a str>,
    pub article: Option<(&'a str, &'a str)>,
    pub existing_context: &'a str,
}

pub fn build_prompt(parts: &PromptParts) -> String {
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
        (None, None) => {
            "No source text is available. Work from your own historical knowledge.".to_string()
        }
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

pub async fn call_ollama(app: &AppState, prompt: &str) -> Result<LlmExpansion, AppError> {
    let num_ctx = app.config.ollama_num_ctx;

    let approx_tokens = prompt.chars().count() / 4;
    println!("Prompt size: ~{approx_tokens} tokens (context window {num_ctx}).");
    if approx_tokens + ANSWER_TOKEN_BUDGET > num_ctx as usize {
        eprintln!(
            "Warning: the prompt may not leave room for the answer; Ollama silently drops the start of a prompt that is too long."
        );
    }

    let url = format!("{}/api/generate", app.config.ollama_url);
    let payload = serde_json::json!({
        "model": app.config.ollama_model,
        "prompt": prompt,
        "stream": false,
        "format": graph_schema(),
        "options": { "temperature": 0.0, "top_p": 0.1, "num_ctx": num_ctx }
    });

    let res = app
        .http
        .post(&url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| {
            AppError::Upstream(format!(
                "could not reach Ollama at {}: {e}",
                app.config.ollama_url
            ))
        })?;

    if !res.status().is_success() {
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        return Err(AppError::Upstream(format!(
            "Ollama returned {status}: {body}"
        )));
    }

    let body: OllamaResponse = res.json().await?;

    serde_json::from_str(&body.response).map_err(|e| {
        AppError::Upstream(format!(
            "the model's output didn't match the graph schema: {e}"
        ))
    })
}
