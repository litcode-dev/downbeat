use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use downbeat::app::{self, Source};
use downbeat::progress::Progress;
use downbeat::{analysis, youtube};

const USAGE: &str = "\
Finds the tempo, time signature and key of a song.

  downbeat                         open the app
  downbeat <file or YouTube link>  print the result here
  downbeat --window <file or link> open the app and analyse straight away";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => app::run(None),
        ["-h" | "--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["--window", song] => app::run(Some(source(song))),
        [song] if !song.starts_with("--") => print(source(song)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn source(song: &str) -> Source {
    match youtube::parse_url(song) {
        Some(url) => Source::YouTube(url),
        None => Source::File(PathBuf::from(song)),
    }
}

fn print(source: Source) -> Result<()> {
    let progress = Arc::new(Progress::default());
    let watched = Arc::downgrade(&progress);
    std::thread::spawn(move || {
        let mut last = String::new();
        while let Some(progress) = watched.upgrade() {
            let stage = progress.status().stage;
            if stage != last {
                eprintln!("{stage}...");
                last = stage;
            }
            drop(progress);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    let song = analysis::analyze_source(&source, &progress)?;
    println!("{}", song.title);
    let result = song.analysis;
    match result.tempo {
        Some(t) => print!("  Tempo           {:.1} BPM", t.bpm),
        None => print!("  Tempo           no steady beat found"),
    }
    match result.tempo.and_then(|t| t.range) {
        Some((low, high)) => println!(" (varies from {low:.0} to {high:.0})"),
        None => println!(),
    }
    match result.meter {
        Some(m) => println!("  Time signature  {}", m.signature),
        None => println!("  Time signature  not clear"),
    }
    match result.key {
        Some(k) => println!("  Key             {}", k.key),
        None => println!("  Key             not clear"),
    }
    Ok(())
}
