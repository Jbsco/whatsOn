/*******************************************************************************
 * Web (WASM) entry point for whatsOn
 *
 * This binary is compiled to WebAssembly by `dx build --platform web`
 * and loaded in the browser to run the Dioxus frontend.
 ******************************************************************************/

use whatson::frontend::App;

fn main() {
    dioxus::launch(App);
}
