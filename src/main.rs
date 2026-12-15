mod adjust;
mod api;
mod batch;
mod block;
mod compare;
mod daily;
mod data;
mod days;
mod detail;
mod draft;
mod edit;
mod external;
mod graph;
mod impact;
mod interactive;
mod journal;
mod keys;
mod library;
mod local;
mod operations;
mod palette;
mod planner;
mod recovery;
mod script;
mod settings;
mod sheet;
mod steps;
mod targets;
mod theme;
mod ui;
mod workout;

use std::{
    fs::File,
    io::{self, IsTerminal},
};

use anyhow::{Context, Result, ensure};
use chrono::Local;

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("fetch") => {
            let weeks: usize = args.next().context("Missing week count")?.parse()?;
            ensure!(weeks <= 12, "Weeks must be an integer from 0 to 12");
            let report =
                data::Report::load(&api::Api::from_env()?, Local::now().date_naive(), weeks)?;
            serde_json::to_writer(io::stdout().lock(), &report)?;
        }
        Some("display") => {
            let width: u16 = args.next().context("Missing terminal width")?.parse()?;
            let color = args.next().as_deref() == Some("color");
            let report: data::Report =
                serde_json::from_reader(File::open("/dev/fd/3").context("Missing report pipe")?)
                    .context("Could not read the training report")?;
            ensure!(
                !report.weeks.is_empty() && report.days.len() == report.weeks.len() * 7,
                "Invalid report date range"
            );
            if io::stdout().is_terminal() && std::env::var("TERM").as_deref() != Ok("dumb") {
                interactive::run(report, api::Api::from_env()?, color)?;
            } else if let Err(err) = ui::print(
                &report,
                width.clamp(30, 240),
                color,
                &settings::Settings::load(),
            ) && err.kind() != io::ErrorKind::BrokenPipe
            {
                return Err(err.into());
            }
        }
        _ => anyhow::bail!("Run intervals-weeks.sh"),
    }
    Ok(())
}
