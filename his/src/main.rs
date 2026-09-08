mod events;
mod chain;

use chain::EventChainGraph;
use events::{CausalEdge, EventCategory, EventNode, LinkType};

fn main() -> Result<(), String>{

    let mut graph = EventChainGraph::new();

    graph.add_event(EventNode {
        id: "evt_revolution".into(),
        title: "Russian Evolution".into(),
        year: 1917,
        category: EventCategory::Political {
            political_situation: "Revolution".into(),
        },
    })?;

    graph.add_event(EventNode {
        id: "evt_migration".into(),
        title: "White Exiles".into(),
        year: 1920,
        category: EventCategory::Demographic {
            shift_volume: 20000,
            cause: "Russian Civil War".into(),
            change_type: "Political refuge".into(),
        },
    })?;

    graph.add_event(EventNode {
        id: "evt_harbin_economy".into(),
        title: "Harbin Housing Crisis".into(),
        year: 1922,
        category: EventCategory::Economic {
            severity_index: 7.5,
            affected_trade_route: "Manchurian Railway".into(),
        },
    })?;

    graph.add_link(
        "evt_revolution",
        "evt_migration",
        CausalEdge {
            link_type: LinkType::DirectCause,
            description: "Political strife, famine and violence brought on by the Civil war forced many to migrate".into(),
            weight: 1.0,
        },
    )?;

    graph.add_link("evt_migration", "evt_harbin_economy", CausalEdge {
        link_type: LinkType::Disruption,
        description: "Sudden population influx overwhelms local infraestructure".into(),
        weight: 0.8
        })?;

    let cascade = graph.get_ripple_effects("evt_revolution")?;

    println!("Total systemic cascade from the 'evt_revolution':");

    for (event, depth) in cascade {
        let indent = " ".repeat(depth);
        println!("{}-> [Depth {}] {} ({})", indent, depth, event.title, event.year);
    }

    Ok(())

}
