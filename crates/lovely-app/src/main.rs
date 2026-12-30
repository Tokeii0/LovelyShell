//! LovelyShell application entry point.

fn main() {
    let _ = (
        lovely_config::CRATE_NAME,
        lovely_term::CRATE_NAME,
        lovely_ai::CRATE_NAME,
        lovely_win::CRATE_NAME,
        lovely_ui::CRATE_NAME,
    );
}
