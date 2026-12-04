#![cfg_attr(target_arch = "wasm32", no_main)]

#[cfg(not(target_arch = "wasm32"))]
#[waft::main]
fn main(app: &mut waft::App) {
    cyberfly_app_lib::launch_app(app);
}
