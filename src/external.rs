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
fn edit(text: &str, line: usize) -> io::Result<Option<String>> {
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
    let vim = editor
        .split_whitespace()
        .next()
        .and_then(|e| std::path::Path::new(e).file_name())
        .and_then(|s| s.to_str())
        .is_some_and(|s| matches!(s, "vi" | "vim" | "nvim" | "vim.basic" | "vim.tiny"));
    let mut syntax = tempfile::Builder::new().suffix(".vim").tempfile()?;
    let command = if vim {
        syntax.write_all(include_bytes!("workout.vim"))?;
        format!("{editor} -S \"$2\" \"+$3\" \"$1\"")
    } else {
        format!("{editor} \"$1\"")
    };
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .arg("sh")
        .arg(&path)
        .arg(syntax.path())
        .arg(line.max(1).to_string())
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
    line: usize,
) -> io::Result<Result<Option<String>, String>> {
    // Ctrl-C belongs to the editor; it must not take the draft along.
    let ignored = Arc::new(AtomicBool::new(false));
    let guard = signal_hook::flag::register(signal_hook::consts::SIGINT, ignored)?;
    ratatui::try_restore()?;
    terminal.show_cursor()?;
    let result = edit(text, line).map_err(|err| err.to_string());
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    signal_hook::low_level::unregister(guard);
    Ok(result)
}

#[test]
fn vim_highlights_fields_and_jumps_between_sections() {
    if Command::new("vim").arg("--version").output().is_err() {
        return;
    }
    let mut buffer = tempfile::NamedTempFile::new().unwrap();
    writeln!(buffer, "### workout 1\nname: Hills\ndate: 2026-12-14\n\n4x\n- 5m 90% Pace\n\n### workout 2\nname: Easy\ndate: 2026-12-15\n\n- 30m 70% Pace").unwrap();
    let mut script = tempfile::NamedTempFile::new().unwrap();
    script.write_all(include_bytes!("workout.vim")).unwrap();
    writeln!(script, r#"
for [ln, col, kind] in [[1,1,'Section'],[2,1,'Field'],[2,7,'Title'],[3,7,'Date'],[5,1,'Count'],[6,3,'Time'],[6,6,'Target'],[6,10,'Role']]
  call assert_equal('Workout'.kind, synIDattr(synID(ln,col,1),'name'))
endfor
normal ]w
call assert_equal(8,line('.'))
normal [w
call assert_equal(1,line('.'))
if len(v:errors)
  for msg in v:errors
    echom msg
  endfor
  cq
endif
qa!
"#).unwrap();
    let output = Command::new("vim")
        .args(["-Nu", "NONE", "-i", "NONE", "-n", "-es", "-V1", "-S"])
        .arg(script.path())
        .arg(buffer.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
