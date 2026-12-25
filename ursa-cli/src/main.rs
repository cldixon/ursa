//! `ursa`: SQL for graph analytics over Parquet, CSV, JSON and Arrow files.
//!
//! ```text
//! ursa -c "SELECT * FROM 'karate_edges.csv' LIMIT 3"
//! ursa --format csv -f query.sql > out.csv
//! echo "SELECT 1" | ursa
//! ursa club.ursa -c "SELECT * FROM degree(karate)"
//! ursa club.ursa          # the interactive shell
//! ```
//!
//! With a database file (`club.ursa`), views, external tables and graphs are
//! kept in it between runs; without one, the session is in memory. With no
//! SQL to run and a terminal on stdin, `ursa` starts the shell ([`shell`],
//! [`repl`]). `-c`, `-f` and stdin run through the shell too, so they may hold
//! dot-commands (`.timer on`, `.mode csv`, `.read FILE`), as in DuckDB.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser};
use datafusion::error::DataFusionError;
use datafusion::prelude::SessionContext;

mod interrupt;
mod notices;
mod repl;
#[cfg(feature = "serve")]
mod serve;
mod startup;

use ursa_shell::print::{is_broken_pipe, OutputFormat, DEFAULT_MAX_ROWS};
use ursa_shell::shell::{Flow, Shell};

/// The agent skill for writing Ursa SQL, which `--skill` prints: a copy of
/// `skills/ursa-sql/SKILL.md` kept in the crate, so the published crate has
/// it too (tests/cli.rs checks that the two match).
const SKILL: &str = include_str!("ursa-sql-skill.md");

/// The end of `--help`.
const AFTER_HELP: &str = concat!(
    "Examples:\n",
    "  ursa -c \"SELECT * FROM 'edges.parquet' LIMIT 3\"         # any file is a table\n",
    "  ursa --format json -c \"SELECT * FROM ursa_functions()\"  # JSON, for programs\n",
    "  ursa club.ursa -f query.sql                             # SQL and dot-commands\n",
    "  ursa club.ursa                                          # the shell (.help)\n",
    "\n",
    "An edge table is a graph:\n",
    "  CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));\n",
    "  SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 5;\n",
    "\n",
    "SELECT * FROM ursa_functions() lists the graph functions and their parameters.\n",
    "ursa --skill prints a guide to writing Ursa SQL, for coding agents.\n",
    "Docs: https://ursagraph.dev/docs/",
);

#[derive(Debug, Parser)]
#[command(
    name = "ursa",
    version = env!("URSA_VERSION"),
    about = "SQL for graph analytics over Parquet, CSV, JSON and Arrow files, local or in object storage.",
    after_help = AFTER_HELP
)]
struct Args {
    /// A database file (.ursa), created if it does not exist. It keeps the
    /// views, external tables and graphs you define. Without one, ursa works in
    /// memory.
    #[arg(value_name = "DATABASE")]
    database: Option<String>,

    /// Open the database without changing it: statements that define or drop
    /// anything are refused, and other processes may write it meanwhile.
    #[arg(long = "readonly", requires = "database")]
    readonly: bool,

    /// Run SQL and exit. Separate statements with ';'. May be repeated.
    #[arg(short = 'c', long = "command", value_name = "SQL")]
    command: Vec<String>,

    /// Run the SQL and dot-commands in a file and exit. May be repeated.
    #[arg(short = 'f', long = "file", value_name = "PATH")]
    file: Vec<PathBuf>,

    /// Output format.
    #[arg(long = "format", value_enum, default_value_t = OutputFormat::Table)]
    format: OutputFormat,

    /// Show at most N rows of a table: the first and last N/2, and a footer
    /// that counts them. 0 shows every row. The other formats write every
    /// row. Also .maxrows N.
    #[arg(long = "max-rows", value_name = "N", default_value_t = DEFAULT_MAX_ROWS)]
    max_rows: usize,

    /// Draw tables at most N characters wide, cutting long values short and
    /// leaving out middle columns. 0: the terminal's width, or no limit when
    /// the output is not a terminal. Also .maxwidth N.
    #[arg(long = "max-width", value_name = "N", default_value_t = 0)]
    max_width: usize,

    /// Run the SQL and dot-commands in FILE at startup, before the shell's
    /// prompt or the -c, --file or stdin SQL. Replaces ~/.ursarc. Also
    /// spelled -init, as in DuckDB.
    #[arg(long = "init", value_name = "FILE", conflicts_with = "no_init")]
    init: Option<PathBuf>,

    /// Run no init file, not even ~/.ursarc. Also spelled -no-init.
    #[arg(long = "no-init")]
    no_init: bool,

    /// Keep no shell history. Otherwise it is kept in ~/.ursa_history, or in
    /// the file $URSA_HISTORY names (set it empty to keep none).
    #[arg(long = "no-history")]
    no_history: bool,

    /// Print a guide to writing Ursa SQL, for coding agents (an agent skill,
    /// in Markdown), and exit.
    #[arg(long = "skill")]
    skill: bool,

    /// Print no notices on stderr (slow index builds, indexes not stored or
    /// evicted); errors are still printed. As SET ursa.notices = 'off'.
    #[arg(short = 'q', long = "quiet")]
    quiet: bool,
}

/// Where SQL comes from, in the order given on the command line.
enum Source {
    Command(String),
    File(PathBuf),
    Stdin(String),
}

fn main() -> ExitCode {
    // `ursa serve [DIR]`: a database file ends in .ursa, so `serve` is never
    // one.
    #[cfg(feature = "serve")]
    if std::env::args_os().nth(1).is_some_and(|a| a == "serve") {
        return serve::main(std::env::args_os().skip(1));
    }
    let matches = Args::command().get_matches_from(as_clap_reads(std::env::args_os()));
    let args = match Args::from_arg_matches(&matches) {
        Ok(args) => args,
        Err(e) => e.exit(),
    };
    if args.skill {
        // A reader that stops early (`ursa --skill | head`) is not an error.
        let _ = io::stdout().write_all(SKILL.as_bytes());
        return ExitCode::SUCCESS;
    }

    if let Some(database) = &args.database {
        if !database.ends_with(".ursa") {
            return fail(&format!(
                "'{database}' is not a database file (those end in .ursa); to run SQL, use \
                 -c \"<sql>\" or --file <path>"
            ));
        }
    }

    let mut sources = sources_in_order(&args, &matches);
    let interactive = sources.is_empty() && io::stdin().is_terminal();
    if interactive && args.format == OutputFormat::Arrow {
        return fail("the shell cannot show the arrow format; use --format arrow with -c or -f");
    }
    if sources.is_empty() && !interactive {
        let mut sql = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut sql) {
            return fail(&format!("cannot read SQL from stdin: {e}"));
        }
        if !sql.trim().is_empty() {
            sources.push(Source::Stdin(sql));
        }
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(&format!("cannot start: {e}")),
    };
    let given = Given {
        format: matches.value_source("format") == Some(ValueSource::CommandLine),
        max_rows: matches.value_source("max_rows") == Some(ValueSource::CommandLine),
        max_width: matches.value_source("max_width") == Some(ValueSource::CommandLine),
    };
    if !interactive {
        // The shell handles Ctrl-C itself: it cancels the statement.
        cancel_on_interrupt();
    }
    let result = runtime.block_on(run(sources, &args, interactive, given));
    // A query cancelled in the shell may still be running on a blocking
    // thread; it has nothing more to say.
    runtime.shutdown_background();
    match result {
        Ok(true) => ExitCode::SUCCESS,
        // The shell has printed the error.
        Ok(false) => ExitCode::FAILURE,
        // A reader that stops early (`ursa … | head`) is not an error.
        Err(e) if is_broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => fail(&ursa_engine::user_message(&e)),
    }
}

/// Which settings were given on the command line, so they win over an init
/// file's `.mode`, `.maxrows` and `.maxwidth`.
#[derive(Debug, Clone, Copy)]
struct Given {
    format: bool,
    max_rows: bool,
    max_width: bool,
}

/// The exit status after SIGINT (128 + 2), as shells report it.
const INTERRUPTED_STATUS: i32 = 130;

/// On SIGINT (Ctrl-C), cancel the `-c`, `-f` or stdin SQL: stop writing
/// results, say `Error: interrupted` and exit with status 130. Exiting ends
/// the query, wherever it is running, and the operating system releases the
/// database's lock. Indexes still being stored are left unstored; their
/// files are written whole or not at all.
///
/// The signal is waited for on a thread of its own, so a query that keeps
/// every worker busy cannot delay it.
fn cancel_on_interrupt() {
    let waiting = std::thread::Builder::new()
        .name("ursa-sigint".into())
        .spawn(|| {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            if runtime.block_on(tokio::signal::ctrl_c()).is_ok() {
                interrupt::interrupt();
                let mut err = io::stderr().lock();
                let _ = writeln!(err, "Error: interrupted");
                let _ = err.flush();
                std::process::exit(INTERRUPTED_STATUS);
            }
        });
    // Without the thread, SIGINT still ends the process (its default).
    drop(waiting);
}

/// `-c` and `--file` sources in the order they were given.
fn sources_in_order(args: &Args, matches: &ArgMatches) -> Vec<Source> {
    let commands = matches
        .indices_of("command")
        .into_iter()
        .flatten()
        .zip(args.command.iter().cloned().map(Source::Command));
    let files = matches
        .indices_of("file")
        .into_iter()
        .flatten()
        .zip(args.file.iter().cloned().map(Source::File));
    let mut sources: Vec<(usize, Source)> = commands.chain(files).collect();
    sources.sort_by_key(|(index, _)| *index);
    sources.into_iter().map(|(_, source)| source).collect()
}

/// `-f` runs a file, as in DuckDB and psql. A missing file named like an
/// output format (`ursa -f json`) was most likely meant as `--format`.
fn format_hint(path: &std::path::Path) -> String {
    use clap::ValueEnum;
    let name = path.to_string_lossy();
    let is_format = OutputFormat::value_variants().iter().any(|f| {
        f.to_possible_value()
            .is_some_and(|v| v.matches(&name, true))
    });
    if is_format && !path.exists() {
        format!("; to choose the output format, use --format {name}")
    } else {
        String::new()
    }
}

/// DuckDB spells its long options with one dash (`-init`); clap needs two.
/// Rewrite `-init` and `-no-init`, except as the value of an option.
///
/// SQL that starts with a comment (`-c "-- counts\nSELECT …"`) looks like an
/// option to clap, so it is passed as `--command=…`. Only text with a space
/// or a line break in it is taken for SQL: in `-c --format json` the SQL is
/// still missing.
fn as_clap_reads(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    const TAKE_VALUES: [&str; 8] = [
        "-c",
        "--command",
        "--file",
        "-f",
        "--format",
        "--init",
        "--max-rows",
        "--max-width",
    ];
    let mut out: Vec<OsString> = Vec::new();
    for arg in args {
        let is_value = out.len() > 1
            && out
                .last()
                .is_some_and(|previous| TAKE_VALUES.iter().any(|option| previous == option));
        let sql = arg
            .to_str()
            .filter(|a| a.starts_with('-') && a.contains(char::is_whitespace));
        if let (true, Some(sql)) = (is_value, sql) {
            if out.last().is_some_and(|o| o == "-c" || o == "--command") {
                let sql = format!("--command={sql}");
                out.pop();
                out.push(sql.into());
                continue;
            }
        }
        let rewritten = match arg.to_str() {
            _ if is_value || out.is_empty() => arg,
            Some("-init") => "--init".into(),
            Some("-no-init") => "--no-init".into(),
            Some(a) if a.starts_with("-init=") => format!("-{a}").into(),
            _ => arg,
        };
        out.push(rewritten);
    }
    out
}

fn fail(message: &str) -> ExitCode {
    eprintln!("Error: {message}");
    ExitCode::FAILURE
}

/// Run the session. `Ok(false)` when a statement failed (the error is
/// printed).
async fn run(
    sources: Vec<Source>,
    args: &Args,
    interactive: bool,
    given: Given,
) -> Result<bool, DataFusionError> {
    let ctx = ursa_engine::new_session();
    // Before the database opens, so what opening it says is heard.
    if !args.quiet {
        notices::to_stderr(&ctx);
    }
    // Open (or create) the database even with no SQL to run, so `ursa
    // club.ursa` makes the file, as Getting Started says.
    if let Some(path) = &args.database {
        let options = ursa_sql::OpenOptions {
            read_only: args.readonly,
            ..Default::default()
        };
        ursa_sql::open_database(&ctx, path, &options).await?;
    }
    let result = run_session(ctx.clone(), sources, args, interactive, given).await;
    // Finish storing the indexes this process built before it exits.
    ursa_engine::database::flush(&ctx.state());
    if std::env::var_os(INDEX_STATS_VAR).is_some() {
        eprintln!(
            "ursa: graph indexes built {}, loaded {}",
            ursa_engine::graph::index_builds(&ctx),
            ursa_engine::graph::index_loads(&ctx)
        );
    }
    result
}

/// Set to print, on exit, how many graph indexes the process built and how
/// many it loaded from the database (for tests and for checking that a
/// database's stored indexes are used).
const INDEX_STATS_VAR: &str = "URSA_INDEX_STATS";

/// Run the init file, then the shell or the SQL given, on `ctx`.
///
/// Errors in the init file are printed and it goes on, as in the shell.
/// The SQL given (`-c`, `-f`, stdin) is a script: each source is read as if
/// typed, dot-commands included, and the first error stops everything
/// ([`Shell::stop_on_error`]).
async fn run_session(
    ctx: SessionContext,
    sources: Vec<Source>,
    args: &Args,
    interactive: bool,
    given: Given,
) -> Result<bool, DataFusionError> {
    let home = startup::home_dir();
    let init = startup::init_file(
        args.init.as_deref(),
        args.no_init,
        interactive,
        home.as_deref(),
    );
    if !interactive && init.is_none() && sources.is_empty() {
        return Ok(true);
    }
    // The shell flushes after each result and message; a script's output is
    // buffered in between.
    let out: Box<dyn Write> = if interactive {
        Box::new(io::stdout())
    } else {
        // Nothing more reaches stdout once SIGINT has cancelled the run.
        Box::new(io::BufWriter::new(interrupt::Interruptible(io::stdout())))
    };
    let mut shell = Shell::new(ctx, args.format, out, io::stderr());
    shell.set_max_rows(args.max_rows);
    shell.set_max_width(args.max_width);
    shell.set_version(env!("URSA_VERSION"));
    // Colour unless NO_COLOR is set (https://no-color.org) or the terminal
    // says it has none.
    let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && std::env::var("TERM").map_or(true, |t| t != "dumb");
    shell.set_error_color(color && io::stderr().is_terminal());
    if io::stdout().is_terminal() {
        // The terminal's width when a table is drawn: it may have been resized.
        let width = || terminal_size::terminal_size().map_or(0, |(w, _)| usize::from(w.0));
        shell.set_screen(Box::new(width), color);
    }
    if interactive {
        println!("{}", banner(args));
    }
    if let Some(init) = init {
        if shell.run_file(&init).await == Flow::Exit {
            return Ok(true);
        }
        // `--format`, `--max-rows` and `--max-width` given on the command
        // line win over a `.mode`, `.maxrows` or `.maxwidth` in the file.
        if given.format {
            shell.set_mode(args.format);
        }
        if given.max_rows {
            shell.set_max_rows(args.max_rows);
        }
        if given.max_width {
            shell.set_max_width(args.max_width);
        }
    }
    if interactive {
        let history = startup::history_file(
            args.no_history,
            std::env::var_os(startup::HISTORY_VAR),
            home.as_deref(),
        );
        repl::run(&mut shell, history, color && io::stdout().is_terminal())
            .await
            .map_err(|e| DataFusionError::External(Box::new(e)))?;
        return Ok(true);
    }

    shell.stop_on_error();
    for source in sources {
        // An error says where it is by these names (URSA-24).
        let (text, name) = match source {
            Source::Command(sql) => (sql, "<command>".to_string()),
            Source::Stdin(sql) => (sql, "<stdin>".to_string()),
            Source::File(path) => (
                std::fs::read_to_string(&path).map_err(|e| {
                    DataFusionError::Execution(format!(
                        "cannot read '{}': {e}{}",
                        path.display(),
                        format_hint(&path)
                    ))
                })?,
                path.display().to_string(),
            ),
        };
        // `.quit` or `.exit` in a script ends it, and the run, without error.
        if shell.run_named(&text, &name).await == Flow::Exit {
            break;
        }
    }
    shell.end_script();
    Ok(!shell.failed())
}

/// The shell's first line: the version, and what the session is.
fn banner(args: &Args) -> String {
    let session = match &args.database {
        Some(path) if args.readonly => format!("database {path} (read-only)"),
        Some(path) => format!("database {path}"),
        None => "in memory".to_string(),
    };
    format!(
        "ursa {}, {session}. Enter .help for commands, .quit to exit.",
        env!("URSA_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(args: &[&str]) -> Vec<String> {
        as_clap_reads(args.iter().map(OsString::from))
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect()
    }

    #[test]
    fn single_dash_init_is_rewritten() {
        assert_eq!(
            rewrite(&["ursa", "-init", "a.sql", "club.ursa"]),
            ["ursa", "--init", "a.sql", "club.ursa"]
        );
        assert_eq!(rewrite(&["ursa", "-no-init"]), ["ursa", "--no-init"]);
        assert_eq!(rewrite(&["ursa", "-init=a.sql"]), ["ursa", "--init=a.sql"]);
        // Not as the value of an option.
        assert_eq!(
            rewrite(&["ursa", "-c", "-init", "--init", "-no-init"]),
            ["ursa", "-c", "-init", "--init", "-no-init"]
        );
        // The program name is left alone.
        assert_eq!(rewrite(&["-init"]), ["-init"]);
    }

    #[test]
    fn flags_parse() {
        let args =
            Args::try_parse_from(rewrite(&["ursa", "-init", "a.sql", "--no-history"])).unwrap();
        assert_eq!(args.init, Some(PathBuf::from("a.sql")));
        assert!(args.no_history && !args.no_init);
        assert!(Args::try_parse_from(["ursa", "--init", "a.sql", "--no-init"]).is_err());
    }

    #[test]
    fn the_banner_names_the_session() {
        let version = env!("URSA_VERSION");
        let args = Args::try_parse_from(["ursa"]).unwrap();
        assert_eq!(
            banner(&args),
            format!("ursa {version}, in memory. Enter .help for commands, .quit to exit.")
        );
        let args = Args::try_parse_from(["ursa", "club.ursa", "--readonly"]).unwrap();
        assert!(
            banner(&args).starts_with(&format!("ursa {version}, database club.ursa (read-only).")),
            "{}",
            banner(&args)
        );
    }
}
