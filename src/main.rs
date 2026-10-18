#![windows_subsystem = "windows"]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Err(e) = shiftdrop::app::run(args) {
        shiftdrop::log::write(&format!("fatal: {e}"));
    }
}
