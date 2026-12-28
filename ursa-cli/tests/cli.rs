//! The `ursa` binary, run as a user runs it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The workspace root, where the docs' data files live.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn karate_edges() -> String {
    workspace()
        .join("datasets/karate_edges.csv")
        .display()
        .to_string()
}

fn ursa(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ursa"))
        .args(args)
        .current_dir(workspace())
        .output()
        .expect("ursa runs")
}

fn ursa_with_stdin(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ursa"))
        .args(args)
        .current_dir(workspace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("ursa runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// stdout of a run that must succeed.
fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "ursa failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// stderr of a run that must fail.
fn err(output: Output) -> String {
    assert!(
        !output.status.success(),
        "ursa should have failed; stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8(output.stderr).unwrap()
}

/// The first line of an error: its message, without the drawing of where
/// it is (URSA-24), which `errors_point_at_the_query` checks.
fn headline(error: String) -> String {
    format!("{}\n", error.lines().next().unwrap_or(""))
}

/// Getting Started, "Query a file", run from the workspace root.
#[test]
fn query_a_file_matches_getting_started() {
    let out = ok(ursa(&[
        "-c",
        "SELECT * FROM 'datasets/karate_edges.csv' LIMIT 3",
    ]));
    assert_eq!(
        out,
        "\
┌───────┬───────┐
│  src  │  dst  │
│ Int64 │ Int64 │
├───────┼───────┤
│     0 │     1 │
│     0 │     2 │
│     0 │     3 │
└───────┴───────┘
"
    );
}

#[test]
fn output_formats() {
    let sql = format!("SELECT * FROM '{}' LIMIT 2", karate_edges());
    assert_eq!(
        ok(ursa(&["--format", "csv", "-c", &sql])),
        "src,dst\n0,1\n0,2\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "tsv", "-c", &sql])),
        "src\tdst\n0\t1\n0\t2\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "json", "-c", &sql])),
        "[{\"src\":0,\"dst\":1},{\"src\":0,\"dst\":2}]\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "ndjson", "-c", &sql])),
        "{\"src\":0,\"dst\":1}\n{\"src\":0,\"dst\":2}\n"
    );
    // DuckDB's Markdown and line modes, and its names for Ursa's (#418).
    assert_eq!(
        ok(ursa(&["--format", "markdown", "-c", &sql])),
        "| src | dst |\n|----:|----:|\n| 0   | 1   |\n| 0   | 2   |\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "line", "-c", &sql])),
        "  src = 0\n  dst = 1\n\n  src = 0\n  dst = 2\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "duckbox", "-c", &sql])),
        ok(ursa(&["--format", "table", "-c", &sql]))
    );
    assert_eq!(
        ok(ursa(&["--format", "jsonlines", "-c", &sql])),
        ok(ursa(&["--format", "ndjson", "-c", &sql]))
    );
    // An Arrow IPC stream starts with the continuation marker.
    let arrow = ursa(&["--format", "arrow", "-c", &sql]);
    assert!(arrow.status.success());
    assert_eq!(&arrow.stdout[..4], &[0xff, 0xff, 0xff, 0xff]);
}

#[test]
fn empty_results_keep_their_header() {
    assert_eq!(
        ok(ursa(&["-c", "SELECT 1 AS x WHERE false"])),
        "┌───────┐\n│   x   │\n│ Int64 │\n└───────┘\n  0 rows\n"
    );
    assert_eq!(
        ok(ursa(&[
            "--format",
            "csv",
            "-c",
            "SELECT 1 AS x WHERE false"
        ])),
        "x\n"
    );
    assert_eq!(
        ok(ursa(&[
            "--format",
            "json",
            "-c",
            "SELECT 1 AS x WHERE false"
        ])),
        "[]\n"
    );
}

/// A statement that fails writes nothing to stdout, not even its header, in
/// any format: the header waits for the first row, or for the end of a
/// result with none (#388). A script sees the error and exit status 1, never
/// a header with no rows.
#[test]
fn a_failing_query_prints_no_header() {
    // Planned, then fails as it runs: a division by zero over a file's rows.
    let sql = format!(
        "SELECT count(*) AS n, sum(1 / (src - src)) AS s FROM '{}'",
        karate_edges()
    );
    for format in [
        "csv", "tsv", "json", "ndjson", "markdown", "line", "arrow", "table",
    ] {
        let out = ursa(&["--format", format, "-c", &sql]);
        assert!(!out.status.success(), "{format}");
        assert!(
            out.stdout.is_empty(),
            "{format}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        let message = String::from_utf8(out.stderr).unwrap();
        assert!(message.contains("Divide by zero"), "{format}: {message}");
    }
    // The statements before it keep their output, as they did.
    let out = ursa(&["--format", "csv", "-c", "SELECT 1 AS a", "-c", &sql]);
    assert!(!out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "a\n1\n");
}

/// An empty result that succeeds still writes its header, in every format
/// that has one.
#[test]
fn an_empty_result_still_prints_its_header() {
    let sql = format!("SELECT src, dst FROM '{}' WHERE src < 0", karate_edges());
    for (format, expected) in [
        ("csv", "src,dst\n"),
        ("tsv", "src\tdst\n"),
        ("json", "[]\n"),
        ("ndjson", ""),
        ("markdown", "| src | dst |\n|----:|----:|\n"),
    ] {
        assert_eq!(
            ok(ursa(&["--format", format, "-c", &sql])),
            expected,
            "{format}"
        );
    }
    let arrow = ursa(&["--format", "arrow", "-c", &sql]);
    assert!(arrow.status.success());
    assert_eq!(&arrow.stdout[..4], &[0xff, 0xff, 0xff, 0xff]);
}

/// `SET ursa.max_paths` with a bad value says what it takes; one below the
/// node count of an ANY SHORTEST search is a notice on stderr, and the rows
/// are the same (#388).
#[test]
fn max_paths_bad_values_and_the_floor_notice() {
    let e = err(ursa(&["-c", "SET ursa.max_paths = -5"]));
    assert_eq!(
        e,
        "Error: ursa.max_paths must be a non-negative integer (0 for no limit); got -5\n"
    );
    let e = err(ursa(&["-c", "SET ursa.max_paths = 'lots'"]));
    assert!(e.contains("got lots"), "{e}");
    let sql = format!(
        "CREATE VIEW ties AS FROM '{}';
         CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
         SET ursa.max_paths = 10;
         SELECT count(*) AS n FROM GRAPH_TABLE (g
           MATCH p = ANY SHORTEST (a WHERE a.id = 0)-[e]->*(b) COLUMNS (b.id AS b))",
        karate_edges()
    );
    let out = ursa(&["--format", "csv", "-c", &sql]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "n\n24\n");
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "ursa: ursa.max_paths 10 is below the node count; ANY SHORTEST keeps up to 34 paths\n"
    );
    let quiet = ursa(&["--quiet", "--format", "csv", "-c", &sql]);
    assert_eq!(String::from_utf8(quiet.stdout).unwrap(), "n\n24\n");
    assert!(quiet.stderr.is_empty());
}

/// A call that follows out-edges by default, on edges stored once per
/// undirected tie, says so on stderr (URSA-149); with a direction given, on a
/// graph stored both ways, or for a function with no direction, it says nothing.
#[test]
fn the_default_direction_on_a_one_way_graph_is_a_notice() {
    let define = format!(
        "CREATE VIEW ties AS FROM '{0}';
         CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
         CREATE VIEW both_ways AS SELECT src, dst FROM '{0}' UNION ALL SELECT dst, src FROM '{0}';
         CREATE PROPERTY GRAPH g2 EDGE TABLES (both_ways SOURCE KEY (src) DESTINATION KEY (dst));",
        karate_edges()
    );
    let run = |query: &str| {
        let out = ursa(&["--format", "csv", "-c", &format!("{define} {query}")]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stderr).unwrap()
    };
    assert_eq!(
        run("SELECT * FROM density(g)"),
        "ursa: density() followed out-edges, the default direction, and no edge of g is stored \
         both ways; if its edges are undirected, pass direction => 'both'\n"
    );
    assert_eq!(
        run("SELECT count(*) FROM algorithms(g, degree(), pagerank(), louvain(), d2 => degree())"),
        "ursa: degree() and pagerank() followed out-edges, the default direction, and no edge \
         of g is stored both ways; if its edges are undirected, pass direction => 'both'\n"
    );
    assert_eq!(run("SELECT * FROM density(g, direction => 'both')"), "");
    assert_eq!(run("SELECT * FROM density(g, direction => 'out')"), "");
    assert_eq!(run("SELECT * FROM diameter(g2)"), "");
    assert_eq!(run("SELECT count(*) FROM louvain(g)"), "");
}

#[test]
fn several_statements_print_each_result() {
    let sql = format!(
        "CREATE VIEW ties AS SELECT * FROM '{}';
         SELECT count(*) AS edges FROM ties;
         SELECT max(dst) AS top FROM ties;",
        karate_edges()
    );
    assert_eq!(
        ok(ursa(&["--format", "csv", "-c", &sql])),
        "edges\n78\ntop\n33\n"
    );
}

#[test]
fn show_ursa_settings() {
    assert_eq!(
        ok(ursa(&[
            "--format",
            "csv",
            "-c",
            "SHOW ursa.index_storage_limit; SET ursa.index_storage_limit = '1GiB'; \
             SHOW ursa.index_storage_limit",
        ])),
        format!(
            "name,value\nursa.index_storage_limit,{AUTO_LIMIT}\nname,value\n\
             ursa.index_storage_limit,1GiB\n"
        )
    );
    let all = ok(ursa(&["--format", "csv", "-c", "SHOW ALL"]));
    assert!(
        all.contains(&format!("\nursa.index_storage_limit,{AUTO_LIMIT}\n")),
        "{all}"
    );
}

/// What SHOW says of `ursa.index_storage_limit` without a database: just the
/// value (#381).
const AUTO_LIMIT: &str = "auto";

#[test]
fn commands_and_files_run_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("q.sql");
    std::fs::write(&file, "SELECT 2 AS b;\n").unwrap();
    let file = file.display().to_string();
    let out = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        "SELECT 1 AS a",
        "--file",
        &file,
        "-c",
        "SELECT 3 AS c",
    ]));
    assert_eq!(out, "a\n1\nb\n2\nc\n3\n");
}

/// `-f` runs a file, as in DuckDB and psql.
#[test]
fn short_f_runs_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("q.sql");
    std::fs::write(&file, "SELECT 2 AS b;\n").unwrap();
    let file = file.display().to_string();
    assert_eq!(ok(ursa(&["--format", "csv", "-f", &file])), "b\n2\n");
}

/// `ursa -f json` reads like the old spelling of `--format json`; say so.
#[test]
fn short_f_with_a_format_name_points_to_format() {
    let message = err(ursa(&["-f", "json", "-c", "SELECT 1"]));
    assert!(
        message.contains("cannot read 'json'")
            && message.contains("to choose the output format, use --format json"),
        "{message}"
    );
}

/// `ursa --format csv … | head`: once the reader is gone, ursa stops
/// quietly with status 0, in every format (#317).
#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_quietly_in_every_format() {
    use std::io::{BufRead, BufReader};
    let sql = "SELECT value, value * 2 AS twice FROM generate_series(1, 300000)";
    for format in ["csv", "tsv", "table", "json", "ndjson"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ursa"))
            .args(["--format", format, "-c", sql])
            .current_dir(workspace())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("ursa runs");
        let mut first = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut first)
            .unwrap();
        // The reader is dropped here: the pipe closes with output pending.
        let out = child.wait_with_output().unwrap();
        assert!(!first.is_empty(), "{format}: no first line");
        assert!(
            out.status.success(),
            "{format}: exit {:?}, stderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{format}");
    }
}

#[test]
fn sql_from_stdin() {
    let sql = format!("SELECT count(*) AS n FROM '{}';", karate_edges());
    let out = ursa_with_stdin(&["--format", "csv"], &sql);
    assert_eq!(ok(out), "n\n78\n");
}

#[test]
fn copy_to_parquet_and_read_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("edges.parquet").display().to_string();
    let copy = format!(
        "COPY (SELECT * FROM '{}' WHERE src = 0) TO '{target}'",
        karate_edges()
    );
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &copy])), "count\n16\n");
    let read = format!("SELECT count(*) AS n, max(dst) AS top FROM '{target}'");
    assert_eq!(
        ok(ursa(&["--format", "csv", "-c", &read])),
        "n,top\n16,31\n"
    );
}

#[test]
fn gzip_csv() {
    use flate2::write::GzEncoder;
    use flate2::Compression;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.csv.gz");
    let mut gz = GzEncoder::new(
        std::fs::File::create(&path).unwrap(),
        Compression::default(),
    );
    gz.write_all(b"src,dst\n0,1\n1,2\n2,0\n").unwrap();
    gz.finish().unwrap();
    let sql = format!(
        "SELECT sum(dst) AS s, count(*) AS n FROM '{}'",
        path.display()
    );
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &sql])), "s,n\n3,3\n");
}

#[test]
fn json_lines_by_extension() {
    use flate2::write::GzEncoder;
    use flate2::Compression;

    let dir = tempfile::tempdir().unwrap();
    let lines = "{\"src\": 0, \"dst\": 1}\n{\"src\": 1, \"dst\": 2}\n";
    std::fs::create_dir(dir.path().join("parts")).unwrap();
    for name in [
        "edges.json",
        "edges.jsonl",
        "edges.ndjson",
        "parts/a.jsonl",
        "parts/b.jsonl",
    ] {
        std::fs::write(dir.path().join(name), lines).unwrap();
    }
    let mut gz = GzEncoder::new(
        std::fs::File::create(dir.path().join("edges.jsonl.gz")).unwrap(),
        Compression::default(),
    );
    gz.write_all(lines.as_bytes()).unwrap();
    gz.finish().unwrap();
    let root = dir.path().display();
    for location in [
        "edges.json",
        "edges.jsonl",
        "edges.ndjson",
        "edges.jsonl.gz",
        "parts/*.jsonl",
        "parts/",
    ] {
        let sql = format!("SELECT count(*) AS n, max(dst) AS top FROM '{root}/{location}'");
        let n = if location.starts_with("parts") { 4 } else { 2 };
        assert_eq!(
            ok(ursa(&["--format", "csv", "-c", &sql])),
            format!("n,top\n{n},2\n"),
            "{location}"
        );
    }
    // COPY writes .jsonl as it writes .json.
    let copy = format!("COPY (SELECT 7 AS x) TO '{root}/out.jsonl'");
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &copy])), "count\n1\n");
    let read = format!("SELECT x FROM '{root}/out.jsonl'");
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &read])), "x\n7\n");
}

#[test]
fn read_functions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("edges.txt"), "0|1\n1|2\n2|0\n").unwrap();
    std::fs::write(dir.path().join("a.csv"), "src,dst\n0,1\n").unwrap();
    std::fs::write(dir.path().join("b.csv"), "src,dst\n1,2\n2,3\n").unwrap();
    std::fs::write(
        dir.path().join("array.json"),
        "[{\"src\": 0, \"dst\": 5}, {\"src\": 1, \"dst\": 6}]",
    )
    .unwrap();
    let root = dir.path().display();
    let csv = |sql: String| ok(ursa(&["--format", "csv", "-c", &sql]));
    assert_eq!(
        csv(format!(
            "SELECT sum(column1) AS s FROM read_csv('{root}/edges.txt', header => false, \
             delim => '|')"
        )),
        "s\n3\n"
    );
    // DuckDB's `name = value` too.
    assert_eq!(
        csv(format!(
            "SELECT count(*) AS n FROM read_csv('{root}/edges.txt', header = false, sep = '|')"
        )),
        "n\n3\n"
    );
    assert_eq!(
        csv(format!(
            "SELECT count(*) AS n FROM read_csv(['{root}/a.csv', '{root}/b.csv'])"
        )),
        "n\n3\n"
    );
    assert_eq!(
        csv(format!(
            "SELECT count(*) AS n FROM read_csv('{root}/*.csv')"
        )),
        "n\n3\n"
    );
    assert_eq!(
        csv(format!(
            "SELECT sum(dst) AS s FROM read_json('{root}/array.json', format => 'array')"
        )),
        "s\n11\n"
    );
    // In a subquery, a CTE and a view.
    assert_eq!(
        csv(format!(
            "CREATE VIEW e AS SELECT * FROM read_csv('{root}/a.csv'); \
             WITH b AS (SELECT * FROM read_csv('{root}/b.csv')) \
             SELECT (SELECT count(*) FROM e) + (SELECT count(*) FROM b) AS n"
        )),
        "n\n3\n"
    );
    assert_eq!(
        headline(err(ursa(&[
            "-c",
            &format!("SELECT * FROM read_cvs('{root}/a.csv')")
        ]))),
        "Error: there is no table function 'read_cvs'; did you mean 'read_csv'?\n"
    );
    let e = err(ursa(&[
        "-c",
        &format!("SELECT * FROM read_csv('{root}/a.csv', qoute => '\"')"),
    ]));
    assert_eq!(
        headline(e.clone()),
        "Error: read_csv() has no option 'qoute'; did you mean 'quote'? (it takes header, \
         delim, sep, delimiter, quote, types, dtypes, column_types, columns, names, nullstr, \
         all_varchar, skip, compression, \
         hive_partitioning)\n"
    );
    // The option is marked (URSA-24).
    let marked = e.lines().nth(4).unwrap();
    let line = e.lines().nth(3).unwrap();
    let at = marked.find('^').unwrap();
    assert_eq!(&line[at..at + 5], "qoute", "{e}");
}

#[test]
fn local_glob_and_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.csv"), "src,dst\n0,1\n").unwrap();
    std::fs::write(dir.path().join("b.csv"), "src,dst\n1,2\n2,3\n").unwrap();
    let root = dir.path().display();
    let glob = format!("SELECT count(*) AS n FROM '{root}/*.csv'");
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &glob])), "n\n3\n");
    let directory = format!("SELECT count(*) AS n FROM '{root}/'");
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &directory])), "n\n3\n");
}

#[test]
fn errors_are_for_people() {
    let e = headline(err(ursa(&["-c", "SELECT * FROM 'no_such_file.csv'"])));
    assert_eq!(e, "Error: no file found at 'no_such_file.csv'\n");

    let e = err(ursa(&["-c", "SELEC 1"]));
    assert!(e.starts_with("Error: syntax error: "), "{e}");
    assert!(!e.contains("ParserError"), "{e}");

    let e = err(ursa(&["-c", "SELECT 'a'::int"]));
    assert!(!e.contains("Optimizer rule"), "{e}");

    // A syntax error anywhere runs nothing.
    let out = ursa(&["-c", "SELECT 1 AS a; SELEC 2"]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

/// Getting Started, "Define a graph", in one invocation. Getting Started omits
/// the `ORDER BY`; it is here because row order is not guaranteed.
#[test]
fn define_a_graph_matches_getting_started() {
    let data = "datasets";
    let sql = format!(
        "CREATE VIEW members AS SELECT * FROM '{data}/karate_nodes.csv';
         CREATE VIEW ties    AS SELECT * FROM '{data}/karate_edges.csv';

         CREATE PROPERTY GRAPH karate
           VERTEX TABLES (members KEY (id))
           EDGE TABLES (
             ties SOURCE KEY (src) REFERENCES members (id)
                  DESTINATION KEY (dst) REFERENCES members (id)
           );

         CREATE PROPERTY GRAPH karate_edges_only
           EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));

         SELECT * FROM karate.nodes ORDER BY id LIMIT 3;"
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬────────┐
│  id   │  club  │
│ Int64 │  Utf8  │
├───────┼────────┤
│     0 │ Mr. Hi │
│     1 │ Mr. Hi │
│     2 │ Mr. Hi │
└───────┴────────┘
"
    );
}

#[test]
fn graphs_last_for_the_invocation() {
    let define = format!(
        "CREATE VIEW ties AS SELECT * FROM '{}';
         CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst))",
        karate_edges()
    );
    let out = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        &define,
        "-c",
        "SELECT count(*) AS nodes FROM g.nodes",
        "-c",
        "SELECT count(*) AS edges FROM g.edges; DROP PROPERTY GRAPH g",
    ]));
    assert_eq!(out, "nodes\n34\nedges\n78\n");

    let e = err(ursa(&["-c", "SELECT * FROM g.nodes"]));
    assert!(e.contains("g.nodes"), "{e}");
    let e = err(ursa(&[
        "-c",
        "CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst) PROPERTIES (x + 1 AS y))",
    ]));
    assert_eq!(
        e,
        "Error: a property that is not a column is not supported yet; compute it in a view, and \
         list the view's column\n \
         --> <command>:1:96\n  \
         |\n\
         1 | CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst) PROPERTIES (x + 1 AS y))\n  \
         |                                                                                                ^\n"
    );
}

#[test]
fn only_ursa_files_are_databases() {
    let e = err(ursa(&["query.sql", "-c", "SELECT 1"]));
    assert!(e.contains("'query.sql' is not a database file"), "{e}");
    let e = err(ursa(&["--readonly", "-c", "SELECT 1"]));
    assert!(e.contains("--readonly"), "{e}");
}

/// With stdin not a terminal and empty, there is nothing to run (the shell
/// starts only on a terminal; see tests/shell_pty.rs).
#[test]
fn no_sql_on_a_pipe_does_nothing() {
    let out = ursa_with_stdin(&[], "");
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "");
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "");
}

/// `-init` runs first, before `-c`; dot-commands in it work, an error in it
/// is printed and the rest runs.
#[test]
fn init_runs_before_the_sql() {
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("setup.sql");
    std::fs::write(
        &init,
        ".mode csv\nCREATE VIEW v AS SELECT 42 AS answer;\nSELECT nope;\n",
    )
    .unwrap();
    let init = init.display().to_string();
    for flag in ["-init", "--init"] {
        let out = ursa(&[flag, &init, "-c", "SELECT * FROM v"]);
        assert!(out.status.success());
        assert_eq!(String::from_utf8(out.stdout).unwrap(), "answer\n42\n");
        let e = String::from_utf8(out.stderr).unwrap();
        // Where the error is: in the init file.
        assert!(
            e.starts_with("Error: ") && e.contains(&format!(" --> {init}:")),
            "{e}"
        );
    }
    // --format on the command line wins over the file's .mode.
    let out = ok(ursa(&[
        "-init",
        &init,
        "--format",
        "json",
        "-c",
        "SELECT * FROM v",
    ]));
    assert_eq!(out, "[{\"answer\":42}]\n");
    // SQL on stdin too.
    let out = ok(ursa_with_stdin(&["-init", &init], "SELECT * FROM v;"));
    assert_eq!(out, "answer\n42\n");
}

/// `~/.ursarc` is for the shell: scripts do not read it.
#[test]
fn scripts_do_not_read_ursarc() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".ursarc"), ".mode csv\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ursa"))
        .args(["-c", "SELECT 1 AS x"])
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(
        ok(out),
        "┌───────┐\n│   x   │\n│ Int64 │\n├───────┤\n│     1 │\n└───────┘\n",
        "~/.ursarc changed a script's output"
    );
    let e = err(ursa(&["-init", "x.sql", "-no-init", "-c", "SELECT 1"]));
    assert!(e.contains("cannot be used with"), "{e}");
}

/// The Getting Started graph: `members` and `ties` over the karate files, and
/// `karate` over them.
fn define_karate() -> String {
    let data = "datasets";
    format!(
        "CREATE VIEW members AS SELECT * FROM '{data}/karate_nodes.csv';
         CREATE VIEW ties    AS SELECT * FROM '{data}/karate_edges.csv';
         CREATE PROPERTY GRAPH karate
           VERTEX TABLES (members KEY (id))
           EDGE TABLES (
             ties SOURCE KEY (src) REFERENCES members (id)
                  DESTINATION KEY (dst) REFERENCES members (id)
           );"
    )
}

/// Getting Started, "Run an algorithm".
#[test]
fn run_an_algorithm_matches_getting_started() {
    let sql = format!(
        "{}
         SELECT id, round(pagerank, 4) AS pagerank
         FROM pagerank(karate, direction => 'both')
         ORDER BY pagerank DESC
         LIMIT 5;",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬──────────┐
│  id   │ pagerank │
│ Int64 │ Float64  │
├───────┼──────────┤
│    33 │   0.1009 │
│     0 │    0.097 │
│    32 │   0.0717 │
│     2 │   0.0571 │
│     1 │   0.0529 │
└───────┴──────────┘
"
    );
}

/// Getting Started, "Combine algorithms and attributes", with the joins
/// written with `ON`: DataFusion 55 cannot plan a chain of four `USING`
/// joins (see `ursa-engine/tests/graph_functions.rs`).
#[test]
fn combine_algorithms_and_attributes() {
    let sql = format!(
        "{}
         SELECT n.id, club, degree, triangle_count AS triangles, louvain AS community
         FROM karate.nodes AS n
         JOIN degree(karate, direction => 'both') AS d ON d.id = n.id
         JOIN triangle_count(karate)               AS t ON t.id = n.id
         JOIN louvain(karate, seed => 1)           AS l ON l.id = n.id
         ORDER BY degree DESC
         LIMIT 5;",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬─────────┬────────┬───────────┬───────────┐
│  id   │  club   │ degree │ triangles │ community │
│ Int64 │  Utf8   │ UInt32 │  UInt64   │  UInt32   │
├───────┼─────────┼────────┼───────────┼───────────┤
│    33 │ Officer │     17 │        15 │         2 │
│     0 │ Mr. Hi  │     16 │        18 │         0 │
│    32 │ Officer │     12 │        13 │         2 │
│     2 │ Mr. Hi  │     10 │        11 │         0 │
│     1 │ Mr. Hi  │      9 │        12 │         0 │
└───────┴─────────┴────────┴───────────┴───────────┘
"
    );
}

/// One `USING` join per algorithm works as written: the function's columns
/// are qualified by its name.
#[test]
fn an_algorithm_joins_using_id() {
    let sql = format!(
        "{}
         SELECT id, club, degree FROM karate.nodes
         JOIN degree(karate, direction => 'both') USING (id)
         ORDER BY degree DESC, id LIMIT 2;",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["--format", "csv", "-c", &sql])),
        "id,club,degree\n33,Officer,17\n0,Mr. Hi,16\n"
    );
}

#[test]
fn graph_function_errors_are_for_people() {
    let sql = format!("{} SELECT * FROM pagerank(karte)", define_karate());
    assert_eq!(
        headline(err(ursa(&["-c", &sql]))),
        "Error: graph 'karte' does not exist; did you mean 'karate'?\n"
    );
}

/// Getting Started, "Find out what is available", after "Define a graph"
/// (`ursa_functions()` is in `ursa_functions_lists_the_catalog`).
#[test]
fn find_out_what_is_available_matches_getting_started() {
    let sql = format!(
        "{}
         CREATE PROPERTY GRAPH karate_edges_only
           EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));",
        define_karate()
    );
    let out = ok(ursa(&[
        "-c",
        &sql,
        "-c",
        "SHOW GRAPHS; DESCRIBE GRAPH karate;",
    ]));
    assert_eq!(
        out,
        "\
┌───────────────────┬────────────┬────────┬─────────────┬──────────────┬────────────┬────────┬────────┐
│       name        │ edge_table │ source │ destination │ vertex_table │ vertex_key │ status │ reason │
│       Utf8        │    Utf8    │  Utf8  │    Utf8     │     Utf8     │    Utf8    │  Utf8  │  Utf8  │
├───────────────────┼────────────┼────────┼─────────────┼──────────────┼────────────┼────────┼────────┤
│ karate            │ ties       │ src    │ dst         │ members      │ id         │ ok     │ NULL   │
│ karate_edges_only │ ties       │ src    │ dst         │ NULL         │ NULL       │ ok     │ NULL   │
└───────────────────┴────────────┴────────┴─────────────┴──────────────┴────────────┴────────┴────────┘
┌────────────┬─────────────┬───────────┬─────────────┬──────────────┐
│ table_name │ column_name │ data_type │    role     │    origin    │
│    Utf8    │    Utf8     │   Utf8    │    Utf8     │     Utf8     │
├────────────┼─────────────┼───────────┼─────────────┼──────────────┤
│ nodes      │ id          │ Int64     │ node id     │ members.id   │
│ nodes      │ club        │ Utf8      │ NULL        │ members.club │
│ edges      │ src         │ Int64     │ source      │ ties.src     │
│ edges      │ dst         │ Int64     │ destination │ ties.dst     │
└────────────┴─────────────┴───────────┴─────────────┴──────────────┘
"
    );

    // As JSON, one object per row, with every column; a null is `null`.
    let out = ok(ursa(&[
        "--format",
        "json",
        "-c",
        &sql,
        "-c",
        "SHOW GRAPHS; DESC GRAPH karate_edges_only",
    ]));
    assert_eq!(
        out,
        "\
[{\"name\":\"karate\",\"edge_table\":\"ties\",\"source\":\"src\",\"destination\":\"dst\",\"vertex_table\":\"members\",\"vertex_key\":\"id\",\"status\":\"ok\",\"reason\":null},\
{\"name\":\"karate_edges_only\",\"edge_table\":\"ties\",\"source\":\"src\",\"destination\":\"dst\",\"vertex_table\":null,\"vertex_key\":null,\"status\":\"ok\",\"reason\":null}]
[{\"table_name\":\"nodes\",\"column_name\":\"id\",\"data_type\":\"Int64\",\"role\":\"node id\",\"origin\":\"ties.src, ties.dst\"},\
{\"table_name\":\"edges\",\"column_name\":\"src\",\"data_type\":\"Int64\",\"role\":\"source\",\"origin\":\"ties.src\"},\
{\"table_name\":\"edges\",\"column_name\":\"dst\",\"data_type\":\"Int64\",\"role\":\"destination\",\"origin\":\"ties.dst\"}]
"
    );

    assert_eq!(
        headline(err(ursa(&["-c", &sql, "-c", "DESCRIBE GRAPH karat"]))),
        "Error: graph 'karat' does not exist; did you mean 'karate'?\n"
    );
}

/// A graph over bare file paths, with no views: the florentine families.
#[test]
fn a_graph_over_file_paths() {
    let data = "datasets";
    let sql = format!(
        "CREATE PROPERTY GRAPH florentine
           EDGE TABLES ('{data}/florentine_edges.csv' SOURCE KEY (src) DESTINATION KEY (dst));
         SHOW GRAPHS;
         SELECT id, degree FROM degree(florentine, direction => 'both')
         ORDER BY degree DESC, id LIMIT 3;
         SELECT count(*) AS families FROM florentine.nodes;"
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌────────────┬─────────────────────────────────┬────────┬─────────────┬──────────────┬────────────┬────────┬────────┐
│    name    │           edge_table            │ source │ destination │ vertex_table │ vertex_key │ status │ reason │
│    Utf8    │              Utf8               │  Utf8  │    Utf8     │     Utf8     │    Utf8    │  Utf8  │  Utf8  │
├────────────┼─────────────────────────────────┼────────┼─────────────┼──────────────┼────────────┼────────┼────────┤
│ florentine │ 'datasets/florentine_edges.csv' │ src    │ dst         │ NULL         │ NULL       │ ok     │ NULL   │
└────────────┴─────────────────────────────────┴────────┴─────────────┴──────────────┴────────────┴────────┴────────┘
┌──────────┬────────┐
│    id    │ degree │
│   Utf8   │ UInt32 │
├──────────┼────────┤
│ Medici   │      6 │
│ Guadagni │      4 │
│ Strozzi  │      4 │
└──────────┴────────┘
┌──────────┐
│ families │
│  Int64   │
├──────────┤
│       15 │
└──────────┘
"
    );
}

#[test]
fn dropping_a_table_a_graph_uses_is_refused() {
    let sql = format!("{} DROP VIEW ties", define_karate());
    assert_eq!(
        headline(err(ursa(&["-c", &sql]))),
        "Error: cannot drop view 'ties': graph 'karate' uses it; drop property graph karate \
         first\n"
    );
    let sql = format!(
        "{} CREATE OR REPLACE VIEW members AS SELECT id AS member, club FROM members",
        define_karate()
    );
    let e = err(ursa(&["-c", &sql]));
    assert!(
        e.starts_with("Error: cannot replace view 'members': graph 'karate' uses it"),
        "{e}"
    );
    // After DROP PROPERTY GRAPH, the views can go, and SHOW TABLES works.
    let sql = format!(
        "{} DROP PROPERTY GRAPH karate; DROP VIEW ties; DROP VIEW members;
         SELECT count(*) AS n FROM information_schema.tables WHERE table_schema = 'public'",
        define_karate()
    );
    assert_eq!(ok(ursa(&["--format", "csv", "-c", &sql])), "n\n0\n");
}

/// Getting Started, "Combine algorithms and attributes", as written: one
/// `algorithms()` call, joined with `USING (id)`.
#[test]
fn combine_algorithms_and_attributes_with_algorithms() {
    let sql = format!(
        "{}
         SELECT id, club, degree, triangles, community
         FROM karate.nodes
         JOIN algorithms(karate,
                         degree(direction => 'both'),
                         triangles => triangle_count(),
                         community => louvain(seed => 1)) USING (id)
         ORDER BY degree DESC
         LIMIT 5;",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬─────────┬────────┬───────────┬───────────┐
│  id   │  club   │ degree │ triangles │ community │
│ Int64 │  Utf8   │ UInt32 │  UInt64   │  UInt32   │
├───────┼─────────┼────────┼───────────┼───────────┤
│    33 │ Officer │     17 │        15 │         2 │
│     0 │ Mr. Hi  │     16 │        18 │         0 │
│    32 │ Officer │     12 │        13 │         2 │
│     2 │ Mr. Hi  │     10 │        11 │         0 │
│     1 │ Mr. Hi  │      9 │        12 │         0 │
└───────┴─────────┴────────┴───────────┴───────────┘
"
    );
}

/// Les Misérables, as Getting Started names it, from the workspace root.
const LESMIS: &str = "CREATE VIEW lesmis_edges AS SELECT * FROM 'datasets/lesmis_edges.csv';
     CREATE PROPERTY GRAPH lesmis
       EDGE TABLES (lesmis_edges SOURCE KEY (src) DESTINATION KEY (dst));";

/// Getting Started, "Weights".
#[test]
fn weights_match_getting_started() {
    let sql = format!(
        "{LESMIS}
         SELECT * FROM pagerank(lesmis, weight => weight, direction => 'both')
         ORDER BY pagerank DESC
         LIMIT 5;"
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌──────────┬──────────────────────┐
│    id    │       pagerank       │
│   Utf8   │       Float64        │
├──────────┼──────────────────────┤
│ Valjean  │   0.0995583148561022 │
│ Marius   │  0.05166805427412376 │
│ Myriel   │  0.03923177918504168 │
│ Cosette  │  0.03690961981216875 │
│ Enjolras │ 0.036616581510694794 │
└──────────┴──────────────────────┘
"
    );
    // The page's second query returns all 77 characters, in six communities;
    // ordered and cut to five rows it prints a table short enough for the page.
    let sql =
        format!("{LESMIS} SELECT * FROM louvain(lesmis, weight => log(1 + weight), seed => 7);");
    let out = ok(ursa(&["--format", "csv", "-c", &sql]));
    assert_eq!(out.lines().count(), 78, "{out}");
    let communities: std::collections::BTreeSet<&str> = out
        .lines()
        .skip(1)
        .map(|l| l.rsplit(',').next().unwrap())
        .collect();
    assert_eq!(communities.len(), 6, "{out}");
    let sql = format!(
        "{LESMIS}
         SELECT * FROM louvain(lesmis, weight => log(1 + weight), seed => 7)
         ORDER BY id
         LIMIT 5;"
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌────────────┬─────────┐
│     id     │ louvain │
│    Utf8    │ UInt32  │
├────────────┼─────────┤
│ Anzelma    │       3 │
│ Babet      │       3 │
│ Bahorel    │       5 │
│ Bamatabois │       1 │
│ BaronessT  │       4 │
└────────────┴─────────┘
"
    );
    assert_eq!(
        err(ursa(&[
            "-c",
            &format!("{LESMIS} SELECT * FROM pagerank(lesmis, weight => weight - 2)")
        ])),
        "Error: weight expression produced a negative value (-1); weights must be non-negative\n"
    );
}

/// Getting Started, "Subgraphs".
#[test]
fn subgraphs_match_getting_started() {
    let sql = format!(
        "{LESMIS}
         CREATE VIEW strong_ties AS SELECT * FROM lesmis_edges WHERE weight >= 3;

         CREATE PROPERTY GRAPH lesmis_strong
           EDGE TABLES (strong_ties SOURCE KEY (src) DESTINATION KEY (dst));

         SELECT count(DISTINCT connected_components) AS groups
         FROM connected_components(lesmis_strong);"
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌────────┐
│ groups │
│ Int64  │
├────────┤
│      3 │
└────────┘
"
    );
}

/// Getting Started, "Traversals": the three queries, in the shell's table
/// format.
#[test]
fn traversals_match_getting_started() {
    // "Member 0 has 16 friends, so this returns 16 rows."
    let sql = format!(
        "{}
         SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both');",
        define_karate()
    );
    let out = ok(ursa(&["--format", "csv", "-c", &sql]));
    assert_eq!(out.lines().count(), 1 + 16, "{out}");
    assert_eq!(out.lines().next(), Some("seed,id,distance"));
    assert!(
        out.lines()
            .skip(1)
            .all(|l| l.starts_with("0,") && l.ends_with(",1")),
        "{out}"
    );

    let sql = format!(
        "{}
         SELECT * FROM hop(karate,
                           seeds => (SELECT id FROM karate.nodes WHERE club = 'Officer'),
                           steps => 2);",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬───────┬──────────┐
│ seed  │  id   │ distance │
│ Int64 │ Int64 │  Int64   │
├───────┼───────┼──────────┤
│     9 │    33 │        1 │
│    14 │    32 │        1 │
│    14 │    33 │        1 │
│    15 │    32 │        1 │
│    15 │    33 │        1 │
│    18 │    32 │        1 │
│    18 │    33 │        1 │
│    20 │    32 │        1 │
│    20 │    33 │        1 │
│    22 │    32 │        1 │
│    22 │    33 │        1 │
│    23 │    25 │        1 │
│    23 │    27 │        1 │
│    23 │    29 │        1 │
│    23 │    32 │        1 │
│    23 │    33 │        1 │
│    23 │    31 │        2 │
│    24 │    25 │        1 │
│    24 │    27 │        1 │
│    24 │    31 │        1 │
│    24 │    33 │        2 │
│    24 │    32 │        2 │
│    25 │    31 │        1 │
│    25 │    32 │        2 │
│    25 │    33 │        2 │
│    26 │    29 │        1 │
│    26 │    33 │        1 │
│    26 │    32 │        2 │
│    27 │    33 │        1 │
│    28 │    31 │        1 │
│    28 │    33 │        1 │
│    28 │    32 │        2 │
│    29 │    32 │        1 │
│    29 │    33 │        1 │
│    30 │    32 │        1 │
│    30 │    33 │        1 │
│    31 │    32 │        1 │
│    31 │    33 │        1 │
│    32 │    33 │        1 │
└───────┴───────┴──────────┘
"
    );

    let sql = format!(
        "{}
         SELECT * FROM shortest_path(karate, source => 0, target => 33, direction => 'both');",
        define_karate()
    );
    assert_eq!(
        ok(ursa(&["-c", &sql])),
        "\
┌───────┬───────┬───────┬─────────┐
│  src  │  dst  │ step  │  cost   │
│ Int64 │ Int64 │ Int64 │ Float64 │
├───────┼───────┼───────┼─────────┤
│     0 │     8 │     0 │     1.0 │
│     8 │    33 │     1 │     2.0 │
└───────┴───────┴───────┴─────────┘
"
    );
    assert_eq!(
        err(ursa(&[
            "-c",
            &format!(
                "{} SELECT * FROM algorithms(karate, hop(seeds => [0]))",
                define_karate()
            )
        ])),
        "Error: algorithms(): hop() is a traversal, which returns rows of its own, not one per \
         node; call it on its own: SELECT * FROM hop(<graph>, seeds => [<id>, ...], steps => 1, \
         direction => 'out', per_seed => true)\n --> <command>:8:48\n  |\n8 |            ); SELECT * FROM \
         algorithms(karate, hop(seeds => [0]))\n  |                                                \
         ^^^\n"
    );
}

/// #416 and #417's repros, as the review ran them: a number outside a
/// parameter's range is an error on stderr, not a plausible table, and
/// `DESCRIBE FROM` lists the columns.
#[test]
fn out_of_range_parameters_and_describe_from() {
    let graph = format!(
        "CREATE PROPERTY GRAPH k EDGE TABLES ('{}' SOURCE KEY (src) DESTINATION KEY (dst));",
        karate_edges()
    );
    for (call, message) in [
        (
            "pagerank(k, damping => -1)",
            "pagerank(damping =>) must be between 0 and 1; got -1",
        ),
        (
            "pagerank(k, max_iter => 0)",
            "pagerank(max_iter =>) must be at least 1; got 0",
        ),
        (
            "betweenness(k, sample => 2)",
            "betweenness(sample =>) must be above 0 and at most 1; got 2",
        ),
        (
            "avg_path_length(k, sample => 5)",
            "avg_path_length(sample =>) must be above 0 and at most 1; got 5",
        ),
        (
            "louvain(k, resolution => -1)",
            "louvain(resolution =>) must be above 0; got -1",
        ),
    ] {
        let stderr = err(ursa(&["-c", &format!("{graph} SELECT * FROM {call}")]));
        assert!(stderr.contains(message), "{call}: {stderr}");
    }
    // The ends of the ranges still run.
    let out = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        &format!(
            "{graph} SELECT count(*) AS n FROM pagerank(k, damping => 1, max_iter => 1, tol => 0)"
        ),
    ]));
    assert_eq!(out, "n\n34\n");

    let described = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        &format!("DESCRIBE FROM '{}'", karate_edges()),
    ]));
    assert_eq!(
        described,
        ok(ursa(&[
            "--format",
            "csv",
            "-c",
            &format!("DESCRIBE SELECT * FROM '{}'", karate_edges()),
        ]))
    );
    assert!(
        described.contains("\nsrc,") && described.contains("\ndst,"),
        "{described}"
    );

    // `.functions NAME` shows a parameter's range.
    let out = ok(ursa(&["-c", ".functions betweenness"]));
    assert!(out.contains("Must be above 0 and at most 1."), "{out}");
}

/// Getting Started, "Find out what is available": `ursa_functions()`, which
/// an agent reads as JSON.
#[test]
fn ursa_functions_lists_the_catalog() {
    let out = ok(ursa(&[
        "--format",
        "json",
        "-c",
        "SELECT * FROM ursa_functions() WHERE name = 'pagerank'",
    ]));
    assert_eq!(
        out,
        "[{\"name\":\"pagerank\",\"family\":\"algorithm\",\
\"summary\":\"PageRank (pull-based fixpoint); a dangling node spreads its score to all nodes. Scores sum to 1 over every node and isolated nodes count too: with a vertex table more keys give lower scores.\",\
\"networkx\":\"nx.pagerank(G, alpha=damping, max_iter=max_iter, tol=tol / n) (in: nx.pagerank(G.reverse()); both: nx.pagerank(U))\",\
\"parameters\":[\
{\"name\":\"damping\",\"type\":\"number\",\"default\":\"0.85\",\"choices\":[],\
\"range\":\"between 0 and 1\",\"doc\":\"Probability of following an edge.\"},\
{\"name\":\"max_iter\",\"type\":\"integer\",\"default\":\"100\",\"choices\":[],\
\"range\":\"at least 1\",\"doc\":\"Iteration cap; a run that reaches it before converging says so in a notice.\"},\
{\"name\":\"tol\",\"type\":\"number\",\"default\":\"1e-6\",\"choices\":[],\
\"range\":\"at least 0\",\"doc\":\"Converged once an iteration changes the scores by less than tol in total (L1). NetworkX stops at node count × tol instead, looser as the graph grows; for its default scores pass tol => 1e-6 * <node count>. 0 runs max_iter iterations, without a notice.\"},\
{\"name\":\"weight\",\"type\":\"expression\",\"default\":\"NULL\",\"choices\":[],\
\"range\":null,\"doc\":\"A non-negative weight per edge; null is unweighted.\"},\
{\"name\":\"direction\",\"type\":\"string\",\"default\":\"'out'\",\"choices\":[\"out\",\"in\",\"both\"],\
\"range\":null,\"doc\":\"Follow out-edges, in-edges, or both (the undirected view).\"},\
{\"name\":\"exclude\",\"type\":\"node ids\",\"default\":\"NULL\",\"choices\":[],\
\"range\":null,\"doc\":\"Node ids to leave out of the graph for this call, with every edge at one of them: a query of one column, a list or one id. NULL leaves none out.\"},\
{\"name\":\"exclude_edges\",\"type\":\"query\",\"default\":\"NULL\",\"choices\":[],\
\"range\":null,\"doc\":\"Edges to leave out of the graph for this call: a query of two columns, source and destination ids; every edge row from the one to the other goes, in its stored direction. NULL leaves none out.\"},\
{\"name\":\"partition\",\"type\":\"expression\",\"default\":\"NULL\",\"choices\":[],\
\"range\":null,\"doc\":\"An expression over the edge table, such as a month column: the call runs once per distinct non-NULL value, over only that value's edges and the nodes at their ends, and each row starts with the value. NULL runs once over the whole graph.\"}],\
\"directions\":[\"out\",\"in\",\"both\"],\
\"outputs\":[{\"name\":\"pagerank\",\"type\":\"Float64\",\"nullable\":false,\"condition\":null}],\
\"same_as\":null,\"duckpgq\":true}]\n"
    );
    let out = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        "SELECT name, family, cardinality(parameters) AS parameters, \
         array_to_string(directions, ' ') AS directions FROM ursa_functions()",
    ]));
    assert_eq!(
        out,
        "\
name,family,parameters,directions
degree,algorithm,5,out in both
pagerank,algorithm,8,out in both
connected_components,algorithm,4,\"\"
triangle_count,algorithm,3,\"\"
clustering_coefficient,algorithm,5,\"\"
betweenness,algorithm,10,out in both
closeness,algorithm,9,out in both
harmonic,algorithm,8,out in both
label_propagation,algorithm,10,\"\"
louvain,algorithm,9,\"\"
leiden,algorithm,7,\"\"
articulation_points,algorithm,5,\"\"
bridges,algorithm,3,\"\"
biconnected_components,algorithm,3,\"\"
edge_betweenness,algorithm,9,out in both
spanning_tree,algorithm,5,\"\"
core_number,algorithm,3,\"\"
edge_support,algorithm,3,\"\"
truss_number,algorithm,3,\"\"
local_bridges,algorithm,3,\"\"
strength,algorithm,5,out in both
eigenvector,algorithm,7,out in both
katz,algorithm,8,out in both
fiedler,algorithm,7,\"\"
robustness,algorithm,7,\"\"
hits,algorithm,6,\"\"
avg_neighbor_degree,algorithm,5,out in both
eccentricity,algorithm,4,out in both
node_reciprocity,algorithm,3,\"\"
directed_triangles,algorithm,3,\"\"
trophic_level,algorithm,6,\"\"
reaching_centrality,algorithm,5,out in
constraint,algorithm,4,\"\"
effective_size,algorithm,4,\"\"
local_efficiency,algorithm,3,\"\"
coloring,algorithm,4,\"\"
independent_set,algorithm,4,\"\"
fastrp,algorithm,9,out in both
layout_fa2,layout,13,\"\"
layout_fr,layout,7,\"\"
neighbors_agg,aggregation,7,out in both
density,statistic,4,out in both
avg_path_length,statistic,5,out in both
diameter,statistic,5,out in both
transitivity,statistic,3,\"\"
assortativity,statistic,7,out both
algebraic_connectivity,statistic,7,\"\"
efficiency,statistic,5,out in both
reciprocity,statistic,3,\"\"
trophic_incoherence,statistic,6,\"\"
flow_hierarchy,statistic,4,\"\"
global_reaching_centrality,statistic,5,out in
describe,statistic,6,out in both
hop,traversal,6,out in both
shortest_path,traversal,6,out in both
distances,traversal,6,out in both
random_walk,traversal,11,out in both
induced_edges,traversal,3,\"\"
max_flow,traversal,7,out in both
max_flow_edges,traversal,7,out in both
min_cut,traversal,7,out in both
node_connectivity,traversal,5,out in both
min_node_cut,traversal,5,out in both
global_min_cut,traversal,3,\"\"
personalized_pagerank,traversal,9,out in both
topological_sort,traversal,3,out in
find_cycle,traversal,3,\"\"
longest_path,traversal,4,out in
node_similarity,traversal,10,out in both
k_shortest_paths,traversal,7,out in both
all_shortest_paths,traversal,7,out in both
bipartite_projection,traversal,6,out in
bipartite_sets,traversal,2,\"\"
max_matching,traversal,2,\"\"
modularity,traversal,5,\"\"
community_stats,traversal,4,\"\"
mixing_matrix,traversal,5,out both
rich_club,traversal,2,\"\"
dyad_census,traversal,2,\"\"
triad_census,traversal,2,\"\"
betweenness_subset,traversal,6,out in both
edge_betweenness_subset,traversal,6,out in both
group_betweenness,traversal,6,out in both
maximal_cliques,traversal,4,\"\"
rewire,traversal,8,out both
temporal_reach,traversal,7,out in both
earliest_arrival,traversal,11,out in both
cascade,traversal,8,out in both
cascade_size,traversal,8,out in both
sir,traversal,9,out in both
influence_maximization,traversal,8,out in both
voterank,traversal,4,out in both
closeness_top_k,traversal,6,out in both
harmonic_top_k,traversal,5,out in both
brokerage_roles,traversal,4,\"\"
algorithms,combinator,3,\"\"
erdos_renyi,generator,5,\"\"
barabasi_albert,generator,3,\"\"
watts_strogatz,generator,4,\"\"
rmat,generator,6,\"\"
stochastic_block_model,generator,4,\"\"
weakly_connected_component,algorithm,3,\"\"
strongly_connected_component,algorithm,3,\"\"
local_clustering_coefficient,algorithm,5,\"\"
"
    );
    assert_eq!(
        headline(err(ursa(&[
            "-c",
            "SELECT * FROM ursa_functions('pagerank')"
        ]))),
        "Error: ursa_functions() takes no arguments: SELECT * FROM ursa_functions()\n"
    );
}

/// A graph made, defined and measured in one session, the same on any number
/// of threads (URSA-194).
#[test]
fn a_generated_graph_is_a_graph_like_any_other() {
    let run = |threads: &str| {
        let sql = "CREATE TABLE people AS SELECT value AS id FROM range(0, 20000); \
                   CREATE TABLE knows AS SELECT * FROM erdos_renyi(n => 20000, p => 0.001, \
                   seed => 1); \
                   CREATE PROPERTY GRAPH g VERTEX TABLES (people KEY (id)) EDGE TABLES (knows \
                   SOURCE KEY (src) REFERENCES people (id) DESTINATION KEY (dst) REFERENCES \
                   people (id)); \
                   CREATE VIEW mixed AS SELECT * FROM rewire(g, direction => 'both', seed => 2); \
                   CREATE PROPERTY GRAPH h EDGE TABLES (mixed SOURCE KEY (src) DESTINATION KEY \
                   (dst)); \
                   SELECT count(*) AS n, sum(a.degree - b.degree) AS moved, \
                   sum(pagerank * a.id) AS score \
                   FROM degree(g, direction => 'both') a JOIN degree(h, direction => 'both') b \
                   USING (id) JOIN pagerank(h, direction => 'both') USING (id)";
        let out = Command::new(env!("CARGO_BIN_EXE_ursa"))
            .args(["--format", "csv", "-c", sql])
            .env("RAYON_NUM_THREADS", threads)
            .output()
            .expect("ursa runs");
        ok(out)
    };
    let one = run("1");
    assert!(one.contains("\n20000,0,"), "{one}");
    assert_eq!(one, run("4"));
}

/// `-f` files and stdin take dot-commands, as `-init` and `.read` do (and as
/// DuckDB's do).
#[test]
fn scripts_take_dot_commands() {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("inner.sql");
    std::fs::write(&inner, "SELECT 2 AS b;\n").unwrap();
    let script = dir.path().join("q.sql");
    std::fs::write(
        &script,
        format!(
            ".timer on\n.mode csv\nSELECT 1 AS a;\n.read {}\n",
            inner.display()
        ),
    )
    .unwrap();
    let out = ok(ursa(&["-f", &script.display().to_string()]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 6, "{out}");
    assert_eq!(&lines[..2], ["a", "1"]);
    assert!(lines[2].starts_with("Run Time (s): real "), "{out}");
    assert_eq!(&lines[3..5], ["b", "2"]);
    assert!(lines[5].starts_with("Run Time (s): real "), "{out}");

    // On stdin too.
    let out = ok(ursa_with_stdin(&[], ".mode json\nSELECT 1 AS a;\n"));
    assert_eq!(out, "[{\"a\":1}]\n");
    let out = ok(ursa_with_stdin(&[], ".help\n"));
    assert!(out.contains(".functions ?NAME?"), "{out}");
    // And in -c.
    let out = ok(ursa(&["-c", ".mode csv", "-c", "SELECT 3 AS c"]));
    assert_eq!(out, "c\n3\n");
}

/// `.quit` and `.exit` end a script, and the run, without error.
#[test]
fn quit_ends_a_script() {
    let out = ok(ursa_with_stdin(
        &["--format", "csv"],
        "SELECT 1 AS a;\n.exit\nSELECT 2 AS b;\n",
    ));
    assert_eq!(out, "a\n1\n");
    let out = ok(ursa(&[
        "--format",
        "csv",
        "-c",
        ".quit",
        "-c",
        "SELECT 2 AS b",
    ]));
    assert_eq!(out, "");
}

/// A script stops at its first error, which names the script's line; a
/// syntax error anywhere in a file or -c runs none of it.
#[test]
fn a_script_stops_at_its_first_error() {
    let out = ursa_with_stdin(
        &["--format", "csv"],
        "SELECT 1 AS a;\nSELECT * FROM nowhere;\nSELECT 2 AS b;\n",
    );
    assert!(!out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "a\n1\n");
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(message.contains("nowhere"), "{message}");

    let out = ursa_with_stdin(
        &["--format", "csv"],
        ".mode json\nSELECT 1 AS a;\n\nSELECT 2\n  FROM t WHERE;\n",
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(
        message.starts_with("Error: syntax error: ") && message.contains(" --> <stdin>:5:15\n"),
        "{message}"
    );

    // An unknown dot-command is an error too.
    let e = err(ursa(&["-c", ".tabels", "-c", "SELECT 1"]));
    assert!(e.contains("did you mean '.tables'?"), "{e}");
}

/// With --format arrow, the output is one Arrow stream: the timer and other
/// dot-command text go to stderr.
#[test]
fn arrow_scripts_keep_the_stream_clean() {
    let out = ursa(&[
        "--format",
        "arrow",
        "-c",
        ".timer on",
        "-c",
        "SELECT 1 AS a",
    ]);
    assert!(out.status.success());
    assert!(out.stdout.starts_with(&[0xff, 0xff, 0xff, 0xff]));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with("Run Time (s): real "), "{stderr}");
    let e = err(ursa(&[
        "--format",
        "arrow",
        "-c",
        "SELECT 1 AS a",
        "-c",
        "SELECT 2 AS b",
    ]));
    assert!(e.contains("--format arrow writes a single result"), "{e}");
}

/// Never silent: a statement that returns rows prints a result, with its
/// header even when there are none; a statement that returns no columns
/// (DDL, SET) prints nothing, as in DuckDB; anything else fails with a
/// message. (NDJSON has no header, so it prints nothing for no rows.)
#[test]
fn every_statement_prints_a_result_or_nothing_by_rule() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.csv").display().to_string();
    let edges = karate_edges();
    let graph = "CREATE VIEW ties AS SELECT * FROM (VALUES (1, 2)) AS t(src, dst); \
                 CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst))";
    // (setup, statement, the result's header, or None for no result)
    let cases: Vec<(&str, String, Option<&str>)> = vec![
        ("", "SELECT 1 AS x WHERE false".into(), Some("x")),
        ("", "FROM (SELECT 1 AS x) WHERE x > 1".into(), Some("x")),
        (
            "",
            format!("FROM '{edges}' WHERE src > 1000"),
            Some("src,dst"),
        ),
        (
            "",
            "WITH a AS (SELECT 1 AS x) SELECT * FROM a WHERE x = 2".into(),
            Some("x"),
        ),
        ("", "VALUES (1) EXCEPT VALUES (1)".into(), Some("column1")),
        (
            "",
            "SHOW GRAPHS".into(),
            Some("name,edge_table,source,destination"),
        ),
        (
            "",
            "SHOW datafusion.execution.batch_size".into(),
            Some("name,value"),
        ),
        (
            "",
            "SHOW ursa.index_storage_limit".into(),
            Some("name,value"),
        ),
        (
            "",
            "DESCRIBE SELECT 1 AS x".into(),
            Some("column_name,data_type"),
        ),
        (
            "",
            format!("COPY (SELECT 1 AS x WHERE false) TO '{target}'"),
            Some("count"),
        ),
        ("", "EXPLAIN SELECT 1".into(), Some("plan_type,plan")),
        (
            "",
            "SELECT name FROM ursa_functions() WHERE name = 'none'".into(),
            Some("name"),
        ),
        (
            graph,
            "SELECT * FROM GRAPH_TABLE (g MATCH (a)-[e]->(b) WHERE a.id > 100 \
             COLUMNS (a.id AS a))"
                .into(),
            Some("a"),
        ),
        (
            graph,
            "SELECT * FROM hop(g, seeds => (SELECT 100))".into(),
            Some("seed,id,distance"),
        ),
        (
            graph,
            "DESCRIBE GRAPH g".into(),
            Some("table_name,column_name"),
        ),
        // DDL and SET: nothing, as in DuckDB.
        ("", "CREATE VIEW v AS SELECT 1 AS x".into(), None),
        (
            "",
            "CREATE TABLE t AS SELECT 1 AS x WHERE false".into(),
            None,
        ),
        (
            "",
            "SET datafusion.execution.batch_size = 1024".into(),
            None,
        ),
        ("", graph.into(), None),
        (graph, "DROP PROPERTY GRAPH g".into(), None),
        (graph, "DROP VIEW IF EXISTS nothing".into(), None),
    ];
    for (setup, statement, header) in &cases {
        let mut args = vec!["--format", "csv"];
        if !setup.is_empty() {
            args.extend(["-c", setup]);
        }
        args.extend(["-c", statement]);
        let out = ursa(&args);
        assert!(
            out.status.success(),
            "{statement}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        match header {
            Some(header) => assert!(
                stdout.starts_with(header) && stdout.ends_with('\n'),
                "{statement} printed:\n{stdout}"
            ),
            None => assert_eq!(stdout, "", "{statement}"),
        }
        // The table and JSON formats print something for a result too.
        if header.is_some() {
            for format in ["table", "json"] {
                let mut args = vec!["--format", format];
                if !setup.is_empty() {
                    args.extend(["-c", setup]);
                }
                args.extend(["-c", statement]);
                let stdout = ok(ursa(&args));
                assert!(!stdout.trim().is_empty(), "{statement} ({format})");
            }
        }
    }
    // What does not parse, or cannot run, fails with a message.
    for statement in ["SELEC 1", "SELECT * FROM nowhere", "SUMMARIZE ties"] {
        let e = err(ursa(&["-c", statement]));
        assert!(e.starts_with("Error: "), "{statement}: {e}");
    }
}

/// DuckDB statements Ursa does not have say what to write instead.
#[test]
fn duckdb_only_syntax_says_what_to_use() {
    let e = err(ursa(&["-c", "SUMMARIZE t"]));
    assert!(
        e.starts_with("Error: SUMMARIZE is not supported; use DESCRIBE t"),
        "{e}"
    );
    let e = err(ursa(&["-c", "SELECT * FROM t USING SAMPLE 10"]));
    assert!(
        e.starts_with("Error: USING SAMPLE is not supported; use ORDER BY random() LIMIT n"),
        "{e}"
    );
}

/// `--skill` prints the agent skill, the copy in the crate of
/// skills/ursa-sql/SKILL.md. The crate is published on its own, so it
/// carries a copy; this test keeps the copy current.
#[test]
fn skill_prints_the_agent_skill() {
    let skill = std::fs::read_to_string(workspace().join("skills/ursa-sql/SKILL.md")).unwrap();
    let copy = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ursa-sql-skill.md");
    assert!(
        std::fs::read_to_string(&copy).unwrap() == skill,
        "{} is out of date: copy skills/ursa-sql/SKILL.md over it",
        copy.display()
    );
    assert_eq!(ok(ursa(&["--skill"])), skill);
}

/// `--help` ends with where to go next: the docs, a graph, the function
/// catalog, JSON for programs and the skill.
#[test]
fn help_points_onward() {
    let help = ok(ursa(&["--help"]));
    for needle in [
        "https://ursagraph.dev/docs/",
        "CREATE PROPERTY GRAPH g EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));",
        "SELECT * FROM ursa_functions()",
        "--format json",
        "ursa --skill",
    ] {
        assert!(help.contains(needle), "{needle} missing from:\n{help}");
    }
}

/// #328: a table shows at most 40 rows, the first and last 20, with a footer
/// that counts them, as DuckDB's does; `--max-rows` and `.maxrows` change it
/// (0: every row), and the other formats write every row.
#[test]
fn a_long_table_shows_its_first_and_last_rows() {
    let sql = "SELECT * FROM generate_series(1, 1234) t(x)";
    let out = ok(ursa(&["-c", sql]));
    let lines: Vec<&str> = out.lines().collect();
    // The header (4 lines: border, name, type, rule), 20 rows, 3 rows of
    // dots, 20 rows, the border and the footer.
    assert_eq!(lines.len(), 4 + 20 + 3 + 20 + 1 + 1, "{out}");
    assert_eq!(lines[4], "│     1 │");
    assert_eq!(lines[23], "│    20 │");
    assert_eq!(&lines[24..27], ["│   ·   │"; 3]);
    assert_eq!(lines[27], "│  1215 │");
    assert_eq!(lines[46], "│  1234 │");
    assert_eq!(lines[47], "└───────┘");
    assert_eq!(lines[48], "  1,234 rows (40 shown)");

    // 40 rows or fewer: all of them, and no footer.
    let out = ok(ursa(&["-c", "SELECT * FROM generate_series(1, 40) t(x)"]));
    assert_eq!(out.lines().count(), 4 + 40 + 1, "{out}");
    assert!(!out.contains("shown"), "{out}");

    let out = ok(ursa(&["--max-rows", "3", "-c", sql]));
    assert_eq!(
        out,
        "\
┌───────┐
│   x   │
│ Int64 │
├───────┤
│     1 │
│     2 │
│   ·   │
│   ·   │
│   ·   │
│  1234 │
└───────┘
  1,234 rows (3 shown)
"
    );
    for args in [
        &["--max-rows", "0", "-c", sql][..],
        &["-c", ".maxrows 0", "-c", sql],
    ] {
        let out = ok(ursa(args));
        assert_eq!(out.lines().count(), 4 + 1234 + 1, "{args:?}");
    }
    let out = ok(ursa(&["-c", ".maxrows 2", "-c", ".maxrows", "-c", sql]));
    assert!(out.starts_with("Tables show at most 2 rows.\n"), "{out}");
    assert!(out.ends_with("1,234 rows (2 shown)\n"), "{out}");
    assert_eq!(
        err(ursa(&["-c", ".maxrows many"])),
        "Error: usage: .maxrows N, a number of rows (0 shows every row); got 'many'\n"
    );
    // Only the table is capped.
    for format in ["csv", "tsv", "ndjson"] {
        let out = ok(ursa(&["--format", format, "-c", sql]));
        let header = usize::from(format != "ndjson");
        assert_eq!(out.lines().count(), header + 1234, "{format}");
    }
    let out = ok(ursa(&["--format", "json", "-c", sql]));
    assert_eq!(out.matches("{\"x\":").count(), 1234);

    // An init file's .maxrows applies, and --max-rows wins over it.
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.sql");
    std::fs::write(&init, ".maxrows 4\n").unwrap();
    let init = init.display().to_string();
    let out = ok(ursa(&["-init", &init, "-c", sql]));
    assert!(out.ends_with("1,234 rows (4 shown)\n"), "{out}");
    let out = ok(ursa(&["-init", &init, "--max-rows", "6", "-c", sql]));
    assert!(out.ends_with("1,234 rows (6 shown)\n"), "{out}");
}

/// #328: SIGINT cancels a `-c` query: `Error: interrupted` on stderr, nothing
/// more on stdout, status 130, and the database's lock released.
#[cfg(unix)]
#[test]
fn sigint_cancels_a_query() {
    use std::os::unix::process::ExitStatusExt;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("club.ursa").display().to_string();
    for long in [
        "SELECT sum(value) AS s FROM generate_series(1, 100000000000)",
        // An algorithm, which runs on a blocking thread.
        "CREATE OR REPLACE VIEW e AS SELECT value % 2000000 AS src, \
         (value * 7919 + 13) % 2000000 AS dst FROM generate_series(1, 20000000); \
         CREATE OR REPLACE PROPERTY GRAPH g \
           EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst)); \
         SELECT count(*) AS n FROM louvain(g)",
    ] {
        let child = Command::new(env!("CARGO_BIN_EXE_ursa"))
            .args([db.as_str(), "-c", "SELECT 1 AS first", "-c", long])
            .current_dir(workspace())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let killed = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(130), "{stderr}");
        assert_eq!(output.status.signal(), None);
        // Index notices (`ursa: building the index for g…`, #327) may come
        // first; the last line is the interruption, and nothing else.
        assert!(stderr.ends_with("Error: interrupted\n"), "{stderr}");
        assert!(
            stderr
                .lines()
                .rev()
                .skip(1)
                .all(|line| line.starts_with("ursa: ")),
            "{stderr}"
        );
        // The result that finished stays printed; nothing comes after it.
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "┌───────┐\n│ first │\n│ Int64 │\n├───────┤\n│     1 │\n└───────┘\n"
        );
        // Another process can open the database at once.
        let out = ok(ursa(&[&db, "-c", "SELECT 2 AS again"]));
        assert!(out.contains("│     2 │"), "{out}");
    }
}

/// #328: `.timer` reports real, user and sys time, as DuckDB does.
#[test]
fn the_timer_reports_real_user_and_sys() {
    let out = ok(ursa(&["-c", ".timer on", "-c", "SELECT 1 AS a"]));
    let last = out.lines().last().unwrap();
    assert!(last.starts_with("Run Time (s): real "), "{out}");
    if cfg!(unix) {
        assert!(last.contains(" user ") && last.contains(" sys "), "{out}");
    }
}

/// #328: a column named `from` (a reserved word) works as a key, also once
/// stored in a database and replayed; a reserved word where SQL cannot take
/// it says to quote it, at a place in the user's text.
#[test]
fn reserved_words_as_names() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("club.ursa").display().to_string();
    ok(ursa(&[
        &db,
        "-c",
        "CREATE VIEW follows AS SELECT * FROM (VALUES (1, 2), (2, 3)) t(\"from\", \"to\");
         CREATE PROPERTY GRAPH g EDGE TABLES (follows SOURCE KEY (from) DESTINATION KEY (to));",
    ]));
    let out = ok(ursa(&[
        &db,
        "--format",
        "csv",
        "-c",
        "SELECT * FROM degree(g) ORDER BY id",
    ]));
    assert_eq!(out, "id,degree\n1,1\n2,1\n3,0\n");
    assert_eq!(
        err(ursa(&["-c", "SELECT from, to FROM t"])),
        "Error: syntax error: Expected: identifier, found: ,. `from` is a reserved word; to use \
         it as a name, quote it: \"from\"\n \
         --> <command>:1:12\n  \
         |\n\
         1 | SELECT from, to FROM t\n  \
         |            ^\n"
    );
}

/// A null in a column of type `Null` shows `NULL`, as other nulls do.
#[test]
fn a_null_column_shows_null() {
    let out = ok(ursa(&["-c", "SELECT NULL AS n, 1 AS i;"]));
    assert_eq!(
        out,
        "\
┌──────┬───────┐
│  n   │   i   │
│ Null │ Int64 │
├──────┼───────┤
│ NULL │     1 │
└──────┴───────┘
"
    );
}

/// `--max-width N` sets the table width, as `.maxwidth N` does, even when
/// the output is not a terminal; it wins over an init file's `.maxwidth`.
#[test]
fn max_width_cuts_a_table_to_fit() {
    let sql = "SELECT 1 a, 'abcdefghijklmnopqrstuvwxyz' b, 3 c, 4 d, 5 e, 6 f;";
    // Not a terminal, and no width given: nothing is cut.
    let out = ok(ursa(&["-c", sql]));
    assert!(out.contains("abcdefghijklmnopqrstuvwxyz"), "{out}");
    let expected = "\
┌───────┬───┬───────┬───────┬───────┐
│   a   │ … │   d   │   e   │   f   │
│ Int64 │ … │ Int64 │ Int64 │ Int64 │
├───────┼───┼───────┼───────┼───────┤
│     1 │ … │     4 │     5 │     6 │
└───────┴───┴───────┴───────┴───────┘
  1 row           6 columns (4 shown)
";
    assert_eq!(ok(ursa(&["--max-width", "40", "-c", sql])), expected);
    assert_eq!(ok(ursa(&["-c", ".maxwidth 40;", "-c", sql])), expected);
    // Only as much as needed: two characters, not down to 20.
    let out = ok(ursa(&[
        "--max-width",
        "70",
        "-c",
        "SELECT repeat('x', 60) AS s, 1 AS n",
    ]));
    assert!(
        out.contains(&format!("│ {}… │     1 │\n", "x".repeat(57))),
        "{out}"
    );
    assert!(out.lines().all(|l| l.chars().count() <= 70), "{out}");

    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.sql");
    std::fs::write(&init, ".maxwidth 30\n").unwrap();
    let init = init.display().to_string();
    let out = ok(ursa(&["-init", &init, "-c", sql]));
    assert!(out.lines().all(|l| l.chars().count() <= 30), "{out}");
    assert_eq!(
        ok(ursa(&["-init", &init, "--max-width", "40", "-c", sql])),
        expected
    );
}

/// With --format arrow, a script whose statements return no result is an
/// error, not an empty output; and `.mode arrow` says how to get one.
#[test]
fn arrow_needs_a_result() {
    let out = ursa(&["--format", "arrow", "-c", "CREATE VIEW v AS SELECT 1 AS a"]);
    assert!(out.stdout.is_empty());
    let e = err(out);
    assert_eq!(
        e,
        "Error: --format arrow writes the result of one query, but no statement returned one; \
         end the script with a query that returns rows\n"
    );
    let e = err(ursa(&["-c", ".mode arrow", "-c", "SELECT 1 AS a"]));
    assert!(
        e.starts_with("Error: .mode cannot switch to the arrow format")
            && e.contains("Give --format arrow on the command line"),
        "{e}"
    );
    // Already writing one, `.mode arrow` is fine.
    let out = ursa(&[
        "--format",
        "arrow",
        "-c",
        ".mode arrow;",
        "-c",
        "SELECT 1 AS a",
    ]);
    assert!(out.status.success());
    assert!(out.stdout.starts_with(&[0xff, 0xff, 0xff, 0xff]));
}

/// A dot-command may end with `;`, and `.describe` takes a name, not SQL.
#[test]
fn dot_commands_take_a_semicolon_and_describe_takes_a_name() {
    let out = ok(ursa(&[
        "-c",
        ".mode csv;",
        "-c",
        "CREATE TABLE \"Mixed\" AS SELECT 1 AS x;",
        "-c",
        ".tables;",
        "-c",
        ".describe Mixed;",
    ]));
    assert!(
        out.starts_with("name,type\nMixed,table\ncolumn_name,"),
        "{out}"
    );
    let out = ursa(&[
        "-c",
        "CREATE VIEW v AS SELECT 1 AS x",
        "-c",
        ".describe v; SELECT 99",
    ]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("99"));
    assert!(err(out).contains("'v; SELECT 99' is not a name"));
}

/// #350: the formats an agent reads keep lists, nulls and empty strings.
#[test]
fn output_formats_keep_lists_nulls_and_empty_strings() {
    let sql = "SELECT NULL AS a, '' AS b, [1, 2] AS l";
    assert_eq!(
        ok(ursa(&["--format", "csv", "-c", sql])),
        "a,b,l\n,\"\",\"[1, 2]\"\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "tsv", "-c", sql])),
        "a\tb\tl\n\t\"\"\t[1, 2]\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "json", "-c", sql])),
        "[{\"a\":null,\"b\":\"\",\"l\":[1,2]}]\n"
    );
    assert_eq!(
        ok(ursa(&["--format", "ndjson", "-c", sql])),
        "{\"a\":null,\"b\":\"\",\"l\":[1,2]}\n"
    );
    assert!(ok(ursa(&["-c", "SELECT NULL AS n"])).contains("│ NULL │"));
}

/// N40: a file that cannot be read is named once, whether it is given by
/// itself, in a glob or in a list, and a Parquet error says Parquet once.
#[test]
fn a_file_that_cannot_be_read_is_named_once() {
    let dir = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::write(dir.join("bad.csv"), "a,b\n1,2\n1,2,3\n").unwrap();
    std::fs::write(dir.join("bad.parquet"), "not parquet\n").unwrap();
    let bad = dir.join("bad.csv").display().to_string();
    let glob = dir.join("b*.csv").display().to_string();
    for from in [
        format!("'{bad}'"),
        format!("'{glob}'"),
        format!("read_csv(['{bad}', '{bad}'])"),
    ] {
        let message = err(ursa(&["-c", &format!("SELECT * FROM {from};")]));
        assert_eq!(message.matches("cannot read").count(), 1, "{message}");
        assert!(
            message.starts_with(&format!("Error: cannot read '{bad}': Csv error: ")),
            "{message}"
        );
    }
    let parquet = dir.join("bad.parquet").display().to_string();
    let message = headline(err(ursa(&["-c", &format!("SELECT * FROM '{parquet}';")])));
    assert_eq!(
        message,
        format!(
            "Error: cannot read '{parquet}': it is not a valid Parquet file: it does not end \
             with the Parquet magic number PAR1\n"
        )
    );
}

/// An empty Parquet file is an error naming it, as in DuckDB, not zero rows:
/// named, in a glob or in a directory, however it is read.
#[test]
fn an_empty_parquet_file_is_an_error_naming_it() {
    let dir = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(dir.path()).unwrap();
    let good = dir.join("a.parquet").display().to_string();
    ursa(&["-c", &format!("COPY (SELECT 1 AS a, 2 AS b) TO '{good}';")]);
    std::fs::write(dir.join("b.parquet"), b"").unwrap();
    let empty = dir.join("b.parquet").display().to_string();
    let glob = dir.join("*.parquet").display().to_string();
    let directory = format!("{}/", dir.display());
    for sql in [
        format!("SELECT * FROM '{empty}';"),
        format!("SELECT * FROM read_parquet('{empty}');"),
        format!("SELECT * FROM '{glob}';"),
        format!("SELECT * FROM read_parquet('{glob}');"),
        format!("SELECT * FROM read_parquet(['{good}', '{empty}']);"),
        format!("SELECT * FROM '{directory}';"),
        format!("CREATE EXTERNAL TABLE t STORED AS PARQUET LOCATION '{directory}';"),
        format!(
            "CREATE PROPERTY GRAPH g EDGE TABLES ('{glob}' SOURCE KEY (a) DESTINATION KEY (b));"
        ),
    ] {
        let message = err(ursa(&["-c", &sql]));
        assert!(
            message.contains(&format!(
                "cannot read '{empty}': it is not a valid Parquet file: the file is empty"
            )),
            "{sql}: {message}"
        );
    }
    let out = ursa(&[
        "-c",
        &format!("SELECT count(*) FROM read_parquet('{good}');"),
    ]);
    assert!(out.status.success(), "{out:?}");
}

/// #332: a truncated or fake Parquet file is an error naming it, however it
/// is read, never a panic (the parquet crate subtracted with overflow on a
/// footer that claims more metadata than the file holds).
#[test]
fn a_truncated_parquet_file_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(dir.path()).unwrap();
    let mut truncated = b"PAR1".to_vec();
    truncated.extend_from_slice(&[0; 16]);
    truncated.extend_from_slice(&1000u32.to_le_bytes());
    truncated.extend_from_slice(b"PAR1");
    std::fs::write(dir.join("x.parquet"), truncated).unwrap();
    std::fs::write(dir.join("y.parquet"), b"PAR1PAR1").unwrap();
    for (file, why) in [
        (
            "x.parquet",
            "its footer says the metadata is 1000 bytes, but the file is 28 bytes; it may be \
             truncated",
        ),
        (
            "y.parquet",
            "it is 8 bytes, and a Parquet file is at least 12",
        ),
    ] {
        let path = dir.join(file).display().to_string();
        for sql in [
            format!("SELECT * FROM '{path}';"),
            format!("SELECT * FROM read_parquet('{path}');"),
            format!(
                "CREATE PROPERTY GRAPH g EDGE TABLES ('{path}' SOURCE KEY (a) DESTINATION KEY (b));"
            ),
        ] {
            let message = err(ursa(&["-c", &sql]));
            assert!(!message.contains("panicked"), "{sql}: {message}");
            assert!(
                message.contains(&format!(
                    "cannot read '{path}': it is not a valid Parquet file: {why}"
                )),
                "{sql}: {message}"
            );
        }
    }
}

/// DuckDB and DuckPGQ habits, through the binary (#417).
#[test]
fn duckdb_habits() {
    let csv = |sql: &str| ok(ursa(&["--format", "csv", "-c", sql]));
    let fails = |sql: &str| err(ursa(&["-c", sql]));
    let edges = karate_edges();

    // DESCRIBE and EXPLAIN of a FROM-first query.
    assert_eq!(
        csv(&format!("DESCRIBE FROM '{edges}'")),
        "column_name,data_type,is_nullable\nsrc,Int64,YES\ndst,Int64,YES\n"
    );
    assert!(csv(&format!("EXPLAIN FROM '{edges}'")).contains("TableScan"));

    // COPY with DuckDB's options.
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("ties.txt").display().to_string();
    assert_eq!(
        csv(&format!(
            "COPY (FROM '{edges}') TO '{out}' (FORMAT csv, HEADER false, DELIMITER '|')"
        )),
        "count\n78\n"
    );
    assert!(std::fs::read_to_string(&out).unwrap().starts_with("0|1\n"));
    let e = fails(&format!(
        "COPY (FROM '{edges}') TO '{out}' (FORMAT csv, PARTITION_BY (src))"
    ));
    assert!(
        e.starts_with("Error: the COPY option PARTITION_BY is not supported"),
        "{e}"
    );

    // Settings.
    assert!(csv("SET threads = 2; SHOW datafusion.execution.target_partitions").ends_with(",2\n"));
    let e = fails("SET memory_limit = '1GB'");
    assert!(e.starts_with("Error: memory_limit is not a setting"), "{e}");

    // An unquoted file name.
    let e = fails("FROM karate_edges.csv");
    assert!(e.contains("quote its path: FROM 'karate_edges.csv'"), "{e}");

    // Graph statements and functions.
    let graph = define_karate();
    assert!(csv(&format!("{graph} SHOW PROPERTY GRAPHS")).contains("karate"));
    assert_eq!(
        csv(&format!("{graph} DROP GRAPH karate; SHOW GRAPHS"))
            .lines()
            .count(),
        1
    );
    let e = fails(&format!("{graph} SELECT pagerank(karate)"));
    assert!(
        e.contains("pagerank is a table function, not a scalar one: call it in FROM, as in SELECT * FROM pagerank(karate)"),
        "{e}"
    );
    let e = fails(&format!("{graph} SELECT id, pagerank FROM karate.nodes"));
    assert!(
        e.contains("join its rows on id, as in SELECT * FROM karate.nodes JOIN pagerank(karate) USING (id)"),
        "{e}"
    );
    let e = fails(&format!(
        "{graph} ALTER PROPERTY GRAPH karate ADD VERTEX TABLES (x)"
    ));
    assert!(e.contains("use CREATE OR REPLACE PROPERTY GRAPH"), "{e}");
    let summary = csv(&format!("{graph} SUMMARIZE PROPERTY GRAPH karate"));
    assert!(summary.contains("\nmembers,true,,,34,"), "{summary}");
    assert!(
        summary.contains("\nties,false,members,members,,78,"),
        "{summary}"
    );

    // ORDER BY ALL, SHOW 'file', TEMP tables.
    assert_eq!(
        csv(&format!(
            "SELECT dst, src FROM '{edges}' ORDER BY ALL DESC LIMIT 1"
        )),
        "dst,src\n33,32\n"
    );
    assert!(csv(&format!("SHOW '{edges}'")).contains("src,Int64,YES"));
    assert_eq!(
        csv("CREATE TEMP TABLE t AS SELECT 1 AS x; SELECT x FROM t"),
        "x\n1\n"
    );

    // DuckDB's function names.
    assert_eq!(
        csv(&format!(
            "SELECT strftime(DATE '2024-03-05', '%d/%m/%Y') AS day, epoch_ms(86400000) AS t, \
             arg_max(dst, src) AS last_dst, array_length(list_value(1, 2)) AS n FROM '{edges}'"
        )),
        "day,t,last_dst,n\n05/03/2024,1970-01-02T00:00:00,33,2\n"
    );
}

/// URSA-24: an error says where in the query it is, as rustc does: under
/// `<command>` for `-c`, the file's name and line for `-f`, `<stdin>` for
/// stdin. Plain text when stderr is not a terminal; with `--format json`,
/// JSON with the span's fields. The exit status is still 1.
#[test]
fn errors_point_at_the_query() {
    let out = ursa(&["-c", "SELECT 1;\nSELECT lenght('abc')"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Error: Invalid function 'lenght'.\n \
         --> <command>:2:8\n  \
         |\n\
         2 | SELECT lenght('abc')\n  \
         |        ^^^^^^\n  \
         = hint: Did you mean 'length'?\n"
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("q.sql");
    std::fs::write(
        &file,
        "-- two statements\nSELECT 1 AS x;\n\nSELECT src,\n       nope\nFROM t;\n",
    )
    .unwrap();
    let shown = file.display().to_string();
    let e = err(ursa(&[
        "-c",
        "CREATE VIEW t AS SELECT 1 AS src",
        "-f",
        &shown,
    ]));
    assert_eq!(
        e,
        format!(
            "Error: No field named nope.\n \
             --> {shown}:5:8\n  \
             |\n\
             5 |        nope\n  \
             |        ^^^^\n  \
             = Valid fields are t.src.\n"
        )
    );
    let e = err(ursa_with_stdin(&[], "SELECT 1;\nSELEC 2;\n"));
    assert!(e.contains(" --> <stdin>:2:1\n"), "{e}");
    assert!(!e.contains('\x1b'), "no colour on a pipe: {e:?}");

    // --format json: the error is JSON, the span its fields.
    let out = ursa(&["--format", "json", "-f", &shown]);
    assert_eq!(out.status.code(), Some(1));
    let e = String::from_utf8(out.stderr).unwrap();
    let value: serde_json::Value = serde_json::from_str(e.trim()).expect(&e);
    assert_eq!(
        value["error"]["message"],
        "table 'datafusion.public.t' not found"
    );
    let span = &value["error"]["span"];
    assert_eq!(span["source"], shown.as_str());
    assert_eq!(
        (span["line"].as_u64(), span["column"].as_u64()),
        (Some(6), Some(6))
    );
    let start = span["start"].as_u64().unwrap() as usize;
    let end = span["end"].as_u64().unwrap() as usize;
    assert_eq!(&std::fs::read_to_string(&file).unwrap()[start..end], "t");
    // An error with no place in the query has no span.
    let e = err(ursa(&["--format", "json", "-c", ".nope"]));
    let value: serde_json::Value = serde_json::from_str(e.trim()).expect(&e);
    assert!(value["error"].get("span").is_none(), "{value}");
}

/// URSA-216: SQL that starts with a comment is SQL, not an option, in the
/// order given among the other sources.
#[test]
fn a_command_may_start_with_a_comment() {
    for option in ["-c", "--command"] {
        let out = ok(ursa(&[
            "--format",
            "csv",
            option,
            "-- the first\nSELECT 1 AS x;",
            "-c",
            "--no space\nSELECT 2 AS x",
        ]));
        assert_eq!(out.replace('\r', ""), "x\n1\nx\n2\n", "{option}");
    }
    // An option where the SQL should be is still an error.
    let e = err(ursa(&["-c", "--format", "csv"]));
    assert!(
        e.contains("a value is required for '--command <SQL>'"),
        "{e}"
    );
}
