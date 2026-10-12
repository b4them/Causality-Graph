use serde::Deserialize;
use serde_json::to_writer_pretty;
use std::fs::File;
use his::chain::GraphFixture;
use std::path::Path;

#[derive(Deserialize)]
struct WikiResponse {
    query: WikiQuery,
}

#[derive(Deserialize)]
struct WikiQuery {
    pages: Vec<WikiPage>,
}

#[derive(Deserialize)]
struct WikiPage {
    title: String,
    extract: String,
}

#[derive(Deserialize)]
struct WikiSearchResponse {
    query: WikiSearchQuery,
}

#[derive(Deserialize)]
struct WikiSearchQuery {
    search: Vec<WikiSearchResult>,
}

#[derive(Deserialize)]
struct WikiSearchResult {
    title: String,
}

#[derive(Deserialize)]
struct OllamaResponse {
    response: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("Fetching data from Wikipedia...");

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: cargo run --bin ingest -- [-- reset] [--year YYYY] <Wikipedia_Topic>");
        eprintln!("Example: cargo run --bin ingest World_War_I");
        std::process::exit(1);
    }

    let mut reset = false;
    let mut topic = String::new();
    let mut year = String::new();

    let mut i = 1;

    while i < args.len() {
        match args[i].as_str() {
            "--reset" => reset = true,
            "--year" => {
                if i + 1 < args.len() {
                    year = args[i + 1].clone();
                    i += 1;
                }
            }
            _ => topic = args[i].clone(),
        }
        i += 1;
    }

    if topic.is_empty() && !reset {
        eprintln!("Error: Please provide a Wikipedia topic.");
        std::process::exit(1);
    }

    let filepath = "fixtures/generated_dataset.json";

    if reset && std::path::Path::new(filepath).exists() {
        std::fs::remove_file(filepath)?;
        println!("Master graph reset.");
    }

    let mut master_fixture: GraphFixture = if Path::new(filepath).exists() {
    let file = File::open(filepath)?;
        serde_json::from_reader(file).unwrap_or(GraphFixture { events: vec![], links: vec![] })
    } else {
        GraphFixture { events: vec![], links: vec![] }
    };

    let client = reqwest::Client::new();

    let search_query = if year.is_empty() {
        topic.clone()
    } else {
        format!("{} {}", topic, year)
    };

    println!("Searching Wikipedia for '{}'...", search_query);

    let search_url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&utf8=&format=json",
        urlencoding::encode(&search_query)
    );

    let search_res = client.get(&search_url)
        .header("User-Agent", "EventChainKnowledgeGraph/1.0 (learning_project)")
        .send()
        .await?
        .error_for_status()?;

    let search_data: WikiSearchResponse = search_res.json().await?;

    if search_data.query.search.is_empty() {
        eprintln!("Error: Wikipedia found no articles matching '{}'.", topic);
        std::process::exit(1);
    }

    let official_title = search_data.query.search[0].title.clone();
    println!("Found official article: '{}'. Fetching summary...", official_title);

    let extract_url = format!(
        "https://en.wikipedia.org/w/api.php?action=query&prop=extracts&exintro=true&explaintext=true&titles={}&format=json&formatversion=2",
        urlencoding::encode(&official_title)
    );

    let extract_res = client.get(&extract_url)
        .header("User-Agent", "EventChainKnowledgeGraph/1.0 (learning_project)")
        .send()
        .await?
        .error_for_status()?;

    let wiki_data: WikiResponse = extract_res.json().await?;

    let page = &wiki_data.query.pages[0];

    let existing_nodes: String = master_fixture.events.iter()
        .map(|e| format!("- ID: {}, Title: '{}'", e.id, e.title))
        .collect::<Vec<String>>()
        .join("\n");

    let existing_context = if existing_nodes.is_empty() {
        "No existing events in the graph yet.".to_string()
    } else {
        format!("EXISTING GRAPH EVENTS:\n{}", existing_nodes)
    };

    println!("Successfully fetched: {}, Sending to Ollama...", page.title);

    let anchor_event = official_title.clone();

    let prompt = format!(
        "You are an expert political economy historian expanding a Knowledge Graph. Your task is to map the immediate causes and consequences of a specific ANCHOR EVENT: '{}'.\n\
        Read this text:\n\n{}\n\n\
        {}\n\n\
        RULES:\n\
        1. ANCHOR-CENTRIC HUB: Every extracted link MUST connect directly to the Anchor Event. You are building a hub-and-spoke model. Do not extract isolated webs.\n\
        2. GLOBAL SPECIFICITY (CRITICAL): The 'title' field MUST be globally unambiguous. NEVER use generic terms like \"Civil War Conclusion\", \"The Treaty\", or \"Assassination\". Always specify the nation or exact historical name (e.g., \"Russian Civil War Conclusion\", \"Treaty of Versailles\").\n\
        3. STRICT CHRONOLOGY: The 'year' of the source ('from') event MUST be less than or equal to the 'year' of the target ('to') event.\n\
        4. EXTENSIVE CONTEXT: The 'context' field MUST be a detailed paragraph (at least 2 to 3 sentences) synthesizing the who, what, when, and why.\n\
        5. DETAILED MECHANISMS: The edge 'description' MUST thoroughly explain the causal relationship in at least 2 sentences.\n\
        6. GRAPH INTEGRITY: Every 'from' and 'to' ID MUST precisely match an 'id' in your events array.\n\
        7. CATEGORIZATION: Use \"Political\", \"Economic\", \"Demographic\", or \"Environmental\".\n\
        8. AGGRESSIVE ENTITY RESOLUTION: You MUST review the EXISTING GRAPH EVENTS. If the Anchor Event or any newly extracted event conceptually matches an existing node (even if the wording is slightly different), you MUST reuse that existing node's exact 'id' and 'title' to ensure the graph connects.\n\
        9. MAXIMUM SPRAWL: Extract a MAXIMUM of 4 to 6 of the most significant macro-events.",
        anchor_event, page.extract, existing_context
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
                        "category": { 
                            "type": "string",
                            "enum": ["Political", "Economic", "Demographic", "Environmental"]
                        },
                        "context": { "type": "string" }
                    },
                    "required": ["id", "title", "year", "category", "context"]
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
                                "link_type": { 
                                    "type": "string",
                                    "enum": ["DirectCause", "Catalyst", "Disruption"]
                                },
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
        "model": "llama3.1",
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

    let mut fixture: GraphFixture = serde_json::from_str(&ollama_data.response)
        .expect("Failed to parse LLM JSON into GraphFixture.");

        let linked_ids: std::collections::HashSet<String> = fixture.links.iter()
        .flat_map(|link| vec![link.from.clone(), link.to.clone()])
        .collect();

    let initial_count = fixture.events.len();
    fixture.events.retain(|event| linked_ids.contains(&event.id));
    let pruned_count = initial_count - fixture.events.len();

    if pruned_count > 0 {
        println!("Rust Pruner: Deleted {} orphaned events generated by the LLM.", pruned_count);
    }

    for new_event in fixture.events {
        if !master_fixture.events.iter().any(|e| e.id == new_event.id) {
            master_fixture.events.push(new_event);
        }
    }
    master_fixture.links.extend(fixture.links);

    let file = File::create(filepath)?;
    to_writer_pretty(file, &master_fixture)?;

    println!("Successfully merded '{}' into the master graph!", topic);

    Ok(())
}

