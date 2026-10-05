pub mod chain;
pub mod events;

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn initialize_engine() -> String {

    String::from("Rust Wasm Engine: Online and ready for graph data.")
}
