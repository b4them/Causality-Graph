use serde::Deserialize;
use serde_json::to_writer_pretty;
use std::fs::File;
use his::chain::GraphFixture;

#[derive(Deserialize)]
struct WikiResponse {
    title: String,
    extract: String,
}

#[derive(Deserialize)]
struct OllamaResponse {
    response: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Fetching data from Wikipedia...");

    let client = reqwest::Client::new();
    let wiki_url = "https://en.wikipedia.org/api/rest_v1/page/summary/Russian_Revolution";

    let response = client
        .get(wiki_url)
        .header("User-Agent", "EventChainKnowledgeGraph/1.0 (learning_project)")
        .send()
        .await?
        .error_for_status()?;

    let wiki_data: WikiResponse = response.json().await?;
    println!("Successfully fetched: {}, Sending to Ollama...", wiki_data.title);

    let prompt = format!(
        "You are an expert political economy historian extracting causal chains. Read this text:\n\n{}\n\n\
        RULES:\n\
        1. 'category' MUST be exactly one of the following JSON objects. You MUST provide thorough, multi-sentence paragraphs for the text fields:\n\
           {{ \"Political\": {{ \"political_situation\": \"[Write a thorough, multi-sentence paragraph explaining the exact historical context, background, and significance.]\" }} }}\n\
           {{ \"Demographic\": {{ \"shift_volume\": [Use realistic absolute historical numbers, e.g., 500000, not 10], \"cause\": \"[Write a detailed paragraph explaining why the people moved]\", \"change_type\": \"[e.g., Rural-to-urban flight, Forced exile]\" }} }}\n\
           {{ \"Economic\": {{ \"severity_index\": [Use a severity scale from 1.0 to 10.0], \"affected_trade_route\": \"[Name the specific economic network and write a full sentence explaining how it was disrupted.]\" }} }}\n\
           {{ \"Enviromental\": {{ \"disaster_type\": \"[Detailed sentence describing the environmental crisis]\", \"duration_years\": [Integer] }} }}\n\
        2. SPELLING: You MUST spell the environmental category exactly as 'Enviromental' (without the 'n' before the 'm').\n\
        3. 'link_type' MUST be exactly: DirectCause, Catalyst, or Disruption.\n\
        4. CAUSAL CONTEXT: The event's primary historical information belongs in the event's category description. The link's 'description' should ONLY explain the precise mechanism connecting the two events.\n\
        5. ACADEMIC RIGOR: Avoid vague generic statements. Use specific names, dates, proper punctuation (periods, commas), and realistic historical metrics. Do not use fragmented sentences.",

        wiki_data.extract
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
                        "category": { "type": "object" }
                    },
                    "required": ["id", "title", "year", "category"]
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
                                "link_type": { "type": "string" },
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
        "model": "llama3.2",
        "prompt": prompt,
        "stream": false,
        "format": schema
    });

    let ollama_res = client
        .post("http://localhost:11434/api/generate")
        .json(&ollama_payload)
        .send()
        .await?
        .error_for_status()?;

    let ollama_data: OllamaResponse = ollama_res.json().await?;
    println!("Received response from Ollama. Parsing into Rust structs...");

    let fixture: GraphFixture = serde_json::from_str(&ollama_data.response)
        .expect("Failed to parse LLM JSON into GraphFixture. The LLM likely hallucinated the schema.");

    let file = File::create("fixtures/generated_dataset.json")?;
    to_writer_pretty(file, &fixture)?;

    println!("Dataset generated sucessfully at fixtures/generated_dataset.json");

    Ok(())
}

