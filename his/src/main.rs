mod events;
mod chain;
use chain::EventChainGraph;

fn main() -> Result<(), String>{

    let mut graph = EventChainGraph::from_json_file("fixtures/revolution.json")?;

    let cascade = graph.get_ripple_effects("evt_revolution")?;

    println!("Total systemic cascade from the 'evt_revolution':");

    for (event, depth) in cascade {
        let indent = " ".repeat(depth);
        println!("{}-> [Depth {}] {} ({})", indent, depth, event.title, event.year);
    }

    Ok(())

}
