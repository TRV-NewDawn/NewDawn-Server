//! The trv-cdn command.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use libretrv_cdn::store::{Added, Source};
use libretrv_cdn::{Result, Store, glyph};

/// Makes the folder of game files that the LibreTRV launcher downloads from.
#[derive(Parser)]
#[command(name = "trv-cdn", version)]
struct Cli {
    /// The folder that the web server hands out.
    #[arg(long, value_name = "FOLDER")]
    store: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the builds in the folder.
    List,
    /// Add the build of a game folder, by the manifest.txt that Glyph left in it.
    Add {
        /// The game's folder, the one that holds Trove_x64.exe.
        game: PathBuf,
        /// A folder with untouched copies of files that the game has changed since.
        #[arg(long, value_name = "FOLDER")]
        originals: Option<PathBuf>,
    },
    /// Add the build that Glyph hands out now. Players keep the server's build until its admin
    /// moves the server.
    Glyph {
        /// Glyph's download server.
        #[arg(long, value_name = "URL", default_value = glyph::LIVE)]
        from: String,
    },
    /// Put one file into a build, such as another client; it replaces the one at that path.
    Put {
        build: String,
        /// Where it goes in the game's folder, such as client.exe.
        path: String,
        file: PathBuf,
    },
    /// Check the SHA-256 of each file.
    Check {
        /// One build; all of them when absent.
        build: Option<String>,
    },
    /// Fetch each missing or wrong file again.
    Repair {
        /// One build; all of them when absent.
        build: Option<String>,
        /// Take the files from this game folder in place of Glyph's newest build.
        #[arg(long, value_name = "FOLDER")]
        game: Option<PathBuf>,
        /// Glyph's download server.
        #[arg(long, value_name = "URL", default_value = glyph::LIVE)]
        from: String,
    },
    /// Remove a build and the files that no other build has.
    Remove { build: String },
    /// Put a compressed copy beside each file that gets smaller by it, for smaller downloads.
    Pack {
        /// One build; all of them when absent.
        build: Option<String>,
    },
    /// Say which builds and files would go when only some builds are kept.
    Clean {
        /// A build to keep; give it once for each.
        #[arg(long, value_name = "BUILD", required = true)]
        keep: Vec<String>,
        /// Delete what it names. It cannot be undone.
        #[arg(long)]
        delete: bool,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("trv-cdn: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let store = Store::open(&cli.store)?;
    match cli.command {
        Command::List => {
            for name in store.builds()? {
                let files = store.build(&name)?.files;
                let bytes: u64 = files.iter().map(|file| file.size).sum();
                println!("{name}: {} files, {}", files.len(), mib(bytes));
            }
        }
        Command::Add { game, originals } => tell(&store.add(&game, originals.as_deref())?),
        Command::Glyph { from } => tell(&store.add_newest(&glyph::Glyph::at(&from))?),
        Command::Put { build, path, file } => {
            store.put_file(&build, &path, &file)?;
            println!("{path} is in {build}");
        }
        Command::Check { build } => {
            let bad = store.check(build.as_deref())?;
            for path in &bad {
                println!("missing or wrong: {path}");
            }
            if !bad.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
            println!("every file is right");
        }
        Command::Repair { build, game, from } => {
            let from = match &game {
                Some(game) => Source::Game(game),
                None => Source::Glyph(glyph::Glyph::at(&from)),
            };
            let left = store.repair(build.as_deref(), &from)?;
            for path in &left {
                println!("still missing or wrong: {path}");
            }
            if !left.is_empty() {
                return Ok(ExitCode::FAILURE);
            }
            println!("every file is right");
        }
        Command::Remove { build } => {
            println!("{build} removed, with {} files", store.remove(&build)?);
        }
        Command::Pack { build } => {
            let packed = store.pack(build.as_deref())?;
            println!(
                "{} of {} files have a compressed copy: {} in place of {}",
                packed.files,
                packed.of,
                mib(packed.bytes),
                mib(packed.from)
            );
        }
        Command::Clean { keep, delete } => {
            let waste = store.waste(&keep)?;
            for name in &waste.kept {
                println!("stays: {name}");
            }
            for name in &waste.builds {
                println!("goes: {name}");
            }
            let (files, size) = (waste.files.len(), mib(waste.bytes));
            println!("goes: {files} files that no kept build has, {size}");
            if delete {
                store.clean(&waste)?;
                println!("deleted");
            } else {
                println!("nothing is deleted yet; add --delete to do it");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn tell(added: &Added) {
    let (files, new) = (added.files, added.new_files);
    println!("{}: {files} files, {}", added.build, mib(added.bytes));
    println!("{new} of them new here, {}", mib(added.new_bytes));
    for path in &added.odd {
        println!("not the size in Glyph's list, changed since: {path}");
    }
}

fn mib(bytes: u64) -> String {
    format!("{} MiB", bytes.div_ceil(1024 * 1024))
}
