#![windows_subsystem = "windows"]

use shiftdrop::settings::Settings;
use shiftdrop::shell;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        // run by the installer: right-click menu and start-with-Windows as chosen in the wizard
        Some("--integrate") => {
            let on = |i: usize| args.get(i).map(|v| v == "1").unwrap_or(true);
            let mut s = Settings::load();
            s.context_menu = on(2);
            let _ = s.save();
            shell::set_context_menu(s.context_menu);
            shell::set_start_with_windows(on(3));
        }
        Some("--unintegrate") => {
            shell::set_context_menu(false);
            shell::set_start_with_windows(false);
        }
        Some("--quit") => shiftdrop::app::quit_running(),
        _ => {
            if let Err(e) = shiftdrop::app::run(args) {
                shiftdrop::log::write(&format!("fatal: {e}"));
            }
        }
    }
}
