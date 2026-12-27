//! The interactive shell, driven through a pseudo-terminal as a person
//! drives it. The read–eval loop itself is unit-tested in `src/shell.rs`;
//! this checks the terminal side: the banner, `~/.ursarc`, the prompts,
//! multi-line input, Ctrl-C, history and Ctrl-D, and colour.
#![cfg(unix)]

use std::process::Command;

use rexpect::session::{spawn_command, PtySession};

const TIMEOUT_MS: u64 = 30_000;

/// The shell in a terminal without colour (`NO_COLOR`), so what is typed is
/// echoed as typed. With colour the line editor redraws the whole line,
/// prompt and all, at each key (see `colour_in_a_colour_terminal`).
fn shell(home: &std::path::Path, args: &[&str]) -> PtySession {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ursa"));
    command
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env_remove("URSA_HISTORY")
        .env("TERM", "xterm")
        .env("NO_COLOR", "1");
    spawn_command(command, Some(TIMEOUT_MS)).expect("ursa starts in a pseudo-terminal")
}

/// In a colour terminal the prompt is orange, keywords are bold as they are
/// typed, and a table's types are dimmed.
#[test]
fn colour_in_a_colour_terminal() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_ursa"));
    command
        .args(["--no-history"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("TERM", "xterm-256color")
        .env_remove("NO_COLOR");
    let mut p = spawn_command(command, Some(TIMEOUT_MS)).expect("ursa starts in a pseudo-terminal");
    p.exp_string("\x1b[1;38;5;208mursa> \x1b[0m").unwrap();
    p.send_line("SELECT 42 AS answer;").unwrap();
    p.exp_string("\x1b[1mSELECT\x1b[0m").unwrap();
    p.exp_string(&bytes("│ \x1b[90mInt64 \x1b[0m │")).unwrap();
    // A string left open goes on in the next line's colour.
    p.send_line("SELECT 'a").unwrap();
    p.exp_string("\x1b[33m'a\x1b[0m").unwrap();
    p.send_line("b' AS s;").unwrap();
    p.exp_string("\x1b[33mb'\x1b[0m \x1b[1mAS\x1b[0m").unwrap();
    p.send_line(".quit").unwrap();
    p.exp_eof().unwrap();
}

/// `s` as rexpect sees it: it reads the terminal a byte at a time, each
/// byte as one `char`, so UTF-8 text (a table's box drawing) must be matched
/// byte by byte.
fn bytes(s: &str) -> String {
    s.bytes().map(char::from).collect()
}

#[test]
fn a_session_in_the_shell() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".ursarc"), ".mode csv\n").unwrap();
    let mut p = shell(home.path(), &["club.ursa"]);

    p.exp_string(&format!(
        "ursa {}, database club.ursa.",
        env!("URSA_VERSION")
    ))
    .unwrap();
    p.exp_string("club> ").unwrap();

    // A statement over two lines, printed as CSV (from ~/.ursarc).
    p.send_line("SELECT 1 AS x,").unwrap();
    p.exp_string("      ").unwrap();
    p.send_line("  'a;b' AS y;").unwrap();
    p.exp_string("x,y\r\n1,a;b\r\n").unwrap();
    p.exp_string("club> ").unwrap();

    // Ursa's own statements, kept in the database.
    p.send_line("CREATE VIEW ties AS SELECT * FROM (VALUES (1, 2)) AS t(src, dst);")
        .unwrap();
    p.exp_string("club> ").unwrap();
    p.send_line(
        "CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));",
    )
    .unwrap();
    p.exp_string("club> ").unwrap();
    p.send_line(".graphs").unwrap();
    p.exp_string("g,ties,src,dst").unwrap();

    // An error, and the session goes on.
    p.send_line(".tabels").unwrap();
    p.exp_string("did you mean '.tables'?").unwrap();
    p.send_line("SELECT nope;").unwrap();
    p.exp_string("Error: ").unwrap();
    p.exp_string("club> ").unwrap();

    // Ctrl-C drops a half-typed statement.
    p.send_line("SELECT 'dropped'").unwrap();
    p.exp_string("      ").unwrap();
    p.send_control('c').unwrap();
    p.exp_string("club> ").unwrap();
    p.send_line("SELECT 2 AS z;").unwrap();
    p.exp_string("z\r\n2\r\n").unwrap();
    p.exp_string("club> ").unwrap();

    // Ctrl-D exits.
    p.send_control('d').unwrap();
    p.exp_eof().unwrap();

    let history = std::fs::read_to_string(home.path().join(".ursa_history")).unwrap();
    assert!(history.contains("SELECT 2 AS z;"), "{history}");
    assert!(history.contains(".graphs"), "{history}");
    assert!(!history.contains("dropped"), "{history}");
    let catalog = std::fs::read_to_string(home.path().join("club.ursa")).unwrap();
    assert!(catalog.contains("CREATE PROPERTY GRAPH g"), "{catalog}");
}

/// The shell uses no CPU to speak of, some seconds after `what` was stopped.
#[track_caller]
fn assert_idle(home: &std::path::Path, what: &str) {
    // The CPU time of the process so far, in clock ticks (a hundredth of a
    // second): the 14th and 15th fields of its `stat`, counted after the
    // command's name, which may hold spaces.
    #[cfg(target_os = "linux")]
    {
        // The shell is the process that runs in `home`.
        let home = home.canonicalize().unwrap();
        let shell = std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .find(|process| std::fs::read_link(process.join("cwd")).is_ok_and(|cwd| cwd == home))
            .expect("the shell's process");
        let ticks = || -> u64 {
            let stat = std::fs::read_to_string(shell.join("stat")).unwrap();
            let fields: Vec<&str> = stat[stat.rfind(')').unwrap() + 1..]
                .split_whitespace()
                .collect();
            fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
        };
        // A turn of an unoptimized build takes a while to end.
        std::thread::sleep(std::time::Duration::from_secs(3));
        let before = ticks();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let used = ticks() - before;
        assert!(
            used < 20,
            "{what} used {used} hundredths of a second of CPU in a second, after it was stopped"
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (home, what);
}

#[test]
fn ctrl_c_cancels_a_running_query() {
    let home = tempfile::tempdir().unwrap();
    let mut p = shell(home.path(), &["--no-history"]);
    p.exp_string("in memory.").unwrap();
    p.exp_string("ursa> ").unwrap();
    // Long enough that it is still running when Ctrl-C arrives.
    p.send_line(
        "SELECT count(*) FROM generate_series(1, 100000000000) a CROSS JOIN generate_series(1, 10) b;",
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    // N39: `Interrupted`, then the prompt, at once.
    let sent = std::time::Instant::now();
    p.send_control('c').unwrap();
    p.exp_string("Interrupted\r\n").unwrap();
    p.exp_string("ursa> ").unwrap();
    let waited = sent.elapsed();
    assert!(waited.as_secs() < 5, "the prompt took {waited:?}");
    // And the query is gone: it does not keep the cores (URSA-247). So is a
    // join on a condition, which gives no rows to say it is still there.
    assert_idle(home.path(), "the cross join");
    p.send_line("SELECT count(*) FROM range(3000000) a(x), range(3000000) b(y) WHERE x * y = -1;")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    p.send_control('c').unwrap();
    p.exp_string("Interrupted\r\n").unwrap();
    p.exp_string("ursa> ").unwrap();
    assert_idle(home.path(), "the join on a condition");
    // An algorithm too, which runs on a blocking thread (#328): the prompt
    // comes back, and the shell still exits at once after it.
    p.send_line(
        "CREATE VIEW e AS SELECT value % 2000000 AS src, (value * 7919 + 13) % 2000000 AS dst \
         FROM generate_series(1, 20000000); \
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst)); \
         SELECT count(*) FROM louvain(g);",
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2000));
    p.send_control('c').unwrap();
    p.exp_string("Interrupted\r\n").unwrap();
    p.exp_string("ursa> ").unwrap();
    p.send_line("SELECT 41 + 1 AS answer;").unwrap();
    p.exp_string(&bytes("│     42 │")).unwrap();
    p.send_line(".quit").unwrap();
    p.exp_eof().unwrap();
    assert!(!home.path().join(".ursa_history").exists());
}
