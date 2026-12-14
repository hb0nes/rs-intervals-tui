//! Handing a workout to the user's own editor.

use std::{
    io::{self, Write},
    process::Command,
    sync::{Arc, atomic::AtomicBool},
};

use ratatui::crossterm::{
    execute,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};

/// Opens `text` in `$VISUAL`, `$EDITOR` or `vi`. `None` when nothing was changed or the editor
/// ended with an error, as `:cq` does.
fn edit(text: &str) -> io::Result<Option<String>> {
    let mut file = tempfile::Builder::new()
        .prefix("workout-")
        .suffix(".txt")
        .tempfile()?;
    file.write_all(text.as_bytes())?;
    // Editors may replace the file, so it is read back by name.
    let path = file.into_temp_path();
    let editor = ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|editor| !editor.trim().is_empty())
        .unwrap_or_else(|| "vi".into());
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&path)
        .env_remove("INTERVALS_API_KEY")
        .status()?;
    if matches!(status.code(), Some(126 | 127)) {
        return Err(io::Error::other(format!("couldn't start {editor}")));
    }
    let edited = std::fs::read_to_string(&path)?;
    Ok(Some(edited).filter(|edited| status.success() && edited != text))
}

/// Gives the terminal to the editor and takes it back.
pub fn run(
    terminal: &mut ratatui::DefaultTerminal,
    text: &str,
) -> io::Result<Result<Option<String>, String>> {
    // Ctrl-C belongs to the editor; it must not take the draft along.
    let ignored = Arc::new(AtomicBool::new(false));
    let guard = signal_hook::flag::register(signal_hook::consts::SIGINT, ignored)?;
    ratatui::try_restore()?;
    terminal.show_cursor()?;
    let result = edit(text).map_err(|err| err.to_string());
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    signal_hook::low_level::unregister(guard);
    Ok(result)
}
