//! The docs and the agent skill, checked against the `ursa` binary.
//!
//! Four checks:
//!
//! - **`site_docs_run`**: the SQL on every page of the docs (the website's
//!   Markdown and MDX pages under `site/src/content/docs/`) runs and prints
//!   what the page shows, and the same for the unpublished pages in
//!   `site/drafts/`.
//! - **`readme_examples_run`**: the same for `README.md` and
//!   `ursa-cli/README.md`.
//! - **`skill_examples_run`**: the same for `skills/ursa-sql/SKILL.md`.
//! - **`function_reference_is_current`**:
//!   `site/src/content/docs/docs/reference/functions.md` is what
//!   `SELECT * FROM ursa_functions()` generates, with Starlight's frontmatter
//!   for a title. To regenerate it, run
//!
//!   ```text
//!   URSA_BLESS=1 cargo test -p ursa-cli --test docs function_reference
//!   ```
//!
//! # The convention for SQL in the docs
//!
//! - A ```` ```sql ```` block runs. A page's blocks run in order, in one
//!   database, `docs.ursa`, in a fresh directory that holds the bundled
//!   datasets (`datasets/`). Each block is one
//!   `ursa docs.ursa -c "<block>"` process, so a block sees every view and
//!   graph the blocks before it defined, as a reader typing them into one
//!   shell would.
//! - A ```` ```text ```` block that directly follows a ```` ```sql ```` block
//!   (only blank lines between) is its output, and is compared exactly with
//!   what the block prints (trailing spaces and blank lines at either end are
//!   ignored). If the expected output starts with `Error:`, the block must
//!   fail, and the text is compared with its error message instead.
//! - A block with no ```` ```text ```` after it must run without error; its
//!   output is not checked.
//! - When the shell's output changes on purpose, rewrite the ```` ```text ````
//!   blocks that differ with what the blocks now print (an error block with
//!   the error), and read the diff:
//!
//!   ```text
//!   URSA_BLESS=1 cargo test -p ursa-cli --test docs _run
//!   ```
//! - `<!-- skip -->` on the line before a ```` ```sql ```` block skips it. Use
//!   it for SQL that cannot run here: object storage, placeholder paths. In an
//!   MDX page, where HTML comments are not allowed, write `{/* skip */}`.
//! - Blocks indented inside an admonition or a content tab count too, and so
//!   do blocks inside a Starlight aside (`:::note` … `:::`).
//! - A fence's info string may carry more than the language, as Starlight's
//!   code blocks allow (```` ```sql title="q.sql" ````): the first word is
//!   the language.
//! - Shell dot-commands and `ursa …` command lines go in ```` ```text ```` or
//!   ```` ```bash ```` blocks, which do not run. The command lines of the
//!   Getting Started page are checked by `tests/getting_started.rs`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// One ```` ```sql ```` block: where it is, its SQL, and its expected output.
#[derive(Debug)]
struct Example {
    line: usize,
    sql: String,
    expected: Option<String>,
    /// Where the expected output's lines are in the page: the first, the
    /// one after the last, and their indent.
    expected_at: Option<(usize, usize, usize)>,
    skip: bool,
}

/// A fenced block: its language, its first line number and its text,
/// dedented to its fence.
struct Fence {
    lang: String,
    line: usize,
    body: String,
    /// The body's lines in the page: the first, the one after the last, and
    /// the fence's indent.
    span: (usize, usize, usize),
    /// Whether `<!-- skip -->` is on the line before it.
    skip: bool,
    /// Whether only blank lines separate it from the previous fence.
    adjacent: bool,
}

/// The marker that skips the block after it: an HTML comment in Markdown, a
/// JSX comment in MDX.
fn is_skip(line: &str) -> bool {
    matches!(line.trim(), "<!-- skip -->" | "{/* skip */}")
}

fn fences(text: &str) -> Vec<Fence> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    // The index of the line after the previous fence's closing line.
    let mut after_previous: Option<usize> = None;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        let Some(info) = trimmed.strip_prefix("```") else {
            i += 1;
            continue;
        };
        let indent = line.len() - trimmed.len();
        let lang = info.split_whitespace().next().unwrap_or("").to_string();
        let skip = i > 0 && is_skip(lines[i - 1]);
        let adjacent =
            after_previous.is_some_and(|start| lines[start..i].iter().all(|l| l.trim().is_empty()));
        let start = i + 1;
        let mut end = start;
        while end < lines.len() && lines[end].trim() != "```" {
            end += 1;
        }
        let body = lines[start..end.min(lines.len())]
            .iter()
            .map(|l| l.get(indent..).unwrap_or(l.trim_start()))
            .collect::<Vec<_>>()
            .join("\n");
        out.push(Fence {
            lang,
            line: i + 1,
            body,
            span: (start, end.min(lines.len()), indent),
            skip,
            adjacent,
        });
        i = end + 1;
        after_previous = Some(i.min(lines.len()));
    }
    out
}

/// The ```` ```sql ```` blocks of a page, each with the ```` ```text ````
/// block that follows it, if any.
fn examples(text: &str) -> Vec<Example> {
    let fences = fences(text);
    let mut out = Vec::new();
    for (i, fence) in fences.iter().enumerate() {
        if fence.lang != "sql" {
            continue;
        }
        let next = fences
            .get(i + 1)
            .filter(|next| next.lang == "text" && next.adjacent);
        out.push(Example {
            line: fence.line,
            sql: fence.body.clone(),
            expected: next.map(|next| next.body.clone()),
            expected_at: next.map(|next| next.span),
            skip: fence.skip,
        });
    }
    out
}

/// Trailing spaces and blank lines at either end don't count.
fn normalize(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_string()
}

/// A fresh directory holding the bundled datasets.
fn data_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let data = workspace().join("datasets");
    for entry in std::fs::read_dir(&data).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            std::fs::copy(&path, dir.path().join(path.file_name().unwrap())).unwrap();
        }
    }
    dir
}

/// Run every example of the page at `path`, in order, in one database.
/// Returns the failures, each naming the page and line.
fn run_page(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let shown = path
        .strip_prefix(workspace())
        .unwrap_or(path)
        .display()
        .to_string();
    let dir = data_dir();
    let mut failures = Vec::new();
    let bless = std::env::var_os("URSA_BLESS").is_some();
    // With URSA_BLESS: the output blocks to rewrite, and their new lines.
    let mut blessed: Vec<((usize, usize, usize), String)> = Vec::new();
    for example in examples(&text) {
        if example.skip {
            continue;
        }
        let output = Command::new(env!("CARGO_BIN_EXE_ursa"))
            .args(["docs.ursa", "-c", &example.sql])
            .current_dir(dir.path())
            .env_remove("URSA_INDEX_STATS")
            .stdin(Stdio::null())
            .output()
            .expect("ursa runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let at = format!("{shown}:{}", example.line);
        match (&example.expected, output.status.success()) {
            (Some(expected), _) if expected.trim_start().starts_with("Error:") => {
                if output.status.success() {
                    failures.push(format!(
                        "{at}: expected an error, but the block ran\n{}",
                        example.sql
                    ));
                } else if normalize(&stderr) != normalize(expected) && bless {
                    blessed.push((example.expected_at.unwrap(), normalize(&stderr)));
                } else if normalize(&stderr) != normalize(expected) {
                    failures.push(format!(
                        "{at}: the error differs\n--- expected\n{}\n--- got\n{}",
                        normalize(expected),
                        normalize(&stderr)
                    ));
                }
            }
            (_, false) => {
                failures.push(format!("{at}: the block failed\n{}\n{stderr}", example.sql))
            }
            (Some(expected), true) => {
                if normalize(&stdout) != normalize(expected) && bless {
                    blessed.push((example.expected_at.unwrap(), normalize(&stdout)));
                } else if normalize(&stdout) != normalize(expected) {
                    failures.push(format!(
                        "{at}: the output differs\n--- expected\n{}\n--- got\n{}",
                        normalize(expected),
                        normalize(&stdout)
                    ));
                }
            }
            (None, true) => {}
        }
    }
    if !blessed.is_empty() {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        for ((start, end, indent), output) in blessed.into_iter().rev() {
            let pad = " ".repeat(indent);
            let new: Vec<String> = output
                .lines()
                .map(|l| format!("{pad}{l}").trim_end().to_string())
                .collect();
            lines.splice(start..end, new);
        }
        let mut page = lines.join("\n");
        if text.ends_with('\n') {
            page.push('\n');
        }
        std::fs::write(path, page).unwrap();
    }
    failures
}

fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            markdown_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "md" || e == "mdx") {
            out.push(path);
        }
    }
}

fn check(pages: &[PathBuf]) {
    let mut failures = Vec::new();
    let mut ran = 0;
    for page in pages {
        ran += examples(&std::fs::read_to_string(page).unwrap())
            .iter()
            .filter(|e| !e.skip)
            .count();
        failures.extend(run_page(page));
    }
    assert!(ran > 0, "no SQL examples found in {pages:?}");
    assert!(
        failures.is_empty(),
        "{} of {ran} SQL examples failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// The docs: the website's pages (site/), and the unpublished drafts in
/// site/drafts/, so a page is still correct when it comes back.
#[test]
fn site_docs_run() {
    let mut pages = Vec::new();
    markdown_files(&workspace().join("site/src/content/docs"), &mut pages);
    markdown_files(&workspace().join("site/drafts"), &mut pages);
    check(&pages);
}

/// The READMEs: the repository's (GitHub) and ursa-cli's (crates.io).
#[test]
fn readme_examples_run() {
    check(&[
        workspace().join("README.md"),
        workspace().join("ursa-cli/README.md"),
    ]);
}

#[test]
fn skill_examples_run() {
    check(&[workspace().join("skills/ursa-sql/SKILL.md")]);
}

#[test]
fn the_convention_is_parsed() {
    let page = "Text.\n\n```sql\nSELECT 1;\n```\n\n```text\nout\n```\n\n\
                <!-- skip -->\n```sql\nSELECT 2;\n```\n\nProse.\n\n```text\nnot output\n```\n\n\
                !!! note\n\n    ```sql\n    SELECT 3;\n    ```\n";
    let examples = examples(page);
    assert_eq!(examples.len(), 3);
    assert_eq!(examples[0].sql, "SELECT 1;");
    assert_eq!(examples[0].expected.as_deref(), Some("out"));
    assert!(!examples[0].skip);
    assert!(examples[1].skip && examples[1].expected.is_none());
    assert_eq!(examples[2].sql, "SELECT 3;");
}

#[test]
fn the_site_convention_is_parsed() {
    let page =
        ":::tip[Title]\n```sql title=\"q.sql\"\nSELECT 1;\n```\n\n```text\nout\n```\n:::\n\n\
                {/* skip */}\n```sql\nSELECT 2;\n```\n";
    let examples = examples(page);
    assert_eq!(examples.len(), 2);
    assert_eq!(examples[0].sql, "SELECT 1;");
    assert_eq!(examples[0].expected.as_deref(), Some("out"));
    assert!(examples[1].skip);
}

// The function reference.

/// Where the generated reference lives.
fn site_reference_path() -> PathBuf {
    workspace().join("site/src/content/docs/docs/reference/functions.md")
}

/// The reference as a Starlight page: its title moves from the `#` heading to
/// the frontmatter, which Starlight needs, and the rest is the same.
fn site_reference(generated: &str) -> String {
    let body = generated.replacen("# Function reference\n\n", "", 1);
    format!(
        "---\ntitle: Function reference\ndescription: Every graph function in Ursa SQL, \
         its parameters and its output, generated from ursa_functions().\n---\n\n{body}"
    )
}

const REGENERATE: &str = "URSA_BLESS=1 cargo test -p ursa-cli --test docs function_reference";

#[test]
fn function_reference_is_current() {
    let output = Command::new(env!("CARGO_BIN_EXE_ursa"))
        .args(["--format", "json", "-c", "SELECT * FROM ursa_functions()"])
        .stdin(Stdio::null())
        .output()
        .expect("ursa runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let generated = reference(&rows);
    let site = site_reference(&generated);
    let pages = [(site_reference_path(), site)];
    if std::env::var_os("URSA_BLESS").is_some() {
        for (path, text) in &pages {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        return;
    }
    for (path, text) in &pages {
        let committed = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            committed == *text,
            "{} is out of date with ursa_functions(). \
             Regenerate it with\n\n    {REGENERATE}\n\nand commit the result.",
            path.strip_prefix(workspace()).unwrap_or(path).display()
        );
    }
}

fn text<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn list<'a>(value: &'a serde_json::Value, key: &str) -> &'a [serde_json::Value] {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map_or(&[], Vec::as_slice)
}

/// A table cell: pipes escaped, empty shown as a dash.
fn cell(text: &str) -> String {
    if text.is_empty() {
        "–".to_string()
    } else {
        text.replace('|', "\\|")
    }
}

fn code(text: &str) -> String {
    format!("`{text}`")
}

const FAMILIES: [(&str, &str); 7] = [
    ("algorithm", "Algorithms"),
    ("statistic", "Statistics"),
    ("aggregation", "Neighbour aggregation"),
    ("layout", "Layouts"),
    ("traversal", "Traversals"),
    ("combinator", "Combining functions"),
    ("generator", "Generators"),
];

/// The reference page, from the rows of `ursa_functions()`.
fn reference(rows: &[serde_json::Value]) -> String {
    let mut out = String::new();
    out.push_str(
        "<!-- Generated from SELECT * FROM ursa_functions(). Do not edit by hand: run\n     ",
    );
    out.push_str(REGENERATE);
    out.push_str("\n-->\n\n");
    out.push_str("# Function reference\n\n");
    out.push_str(
        "Every graph function Ursa's SQL engine offers. The page is generated from \
         `SELECT * FROM ursa_functions()`, so it matches the engine you run.\n\n\
         An algorithm or a statistic takes the graph as its first argument, then named \
         parameters with `=>`. It returns one row per node: the node's `id` and its output \
         columns. `neighbors_agg` does too, from a value per node it reads, and so does a \
         layout, its columns the node's position, `x` and `y`, and `fastrp`, whose one column \
         is a list, the node's vector. `bridges`, \
         `biconnected_components`, `edge_betweenness`, `edge_support`, `truss_number`, \
         `local_bridges` and `spanning_tree` return one row per \
         edge instead: the edge's ends, `src` and `dst`, \
         and its row in the edge table, `edge`, then any value (`biconnected_components`'s \
         component, `edge_betweenness`'s score, `local_bridges`'s span, `spanning_tree`'s weight). \
         A traversal returns rows of its own: the nodes reached, a path's edges, walks, or a \
         flow, the edges that carry it and the edges that limit it. `modularity` and \
         `community_stats`, listed with them, score communities given as a query, and \
         `mixing_matrix`, `rich_club`, `dyad_census` and `triad_census` describe the whole \
         graph in several rows. \
         `betweenness_subset` and `edge_betweenness_subset` return a score per node and per \
         edge, for the paths between two sets of nodes, and `group_betweenness` one row. \
         `maximal_cliques` returns a row per clique and member. \
         `global_min_cut` returns the side of each node of the whole graph's lightest cut. \
         `temporal_reach` and `earliest_arrival` follow edges with times, in an order the times \
         allow. \
         `rewire` returns the edges of a random graph with the same degrees. \
         `cascade`, `cascade_size` and `sir` simulate a spread from some nodes, and return a row \
         per node, one row and a row per step; `influence_maximization` and `voterank` return \
         the nodes they choose, in order. \
         `closeness_top_k` and `harmonic_top_k` return the first rows of `closeness` and \
         `harmonic`, ranked. `brokerage_roles` returns a row per node: the ways it stands \
         between two others, by group. \
         `algorithms` runs several per-node functions in one call. A generator takes no graph: \
         it returns the edges of a random one, to define a graph over.\n\n\
         A parameter's default is the SQL literal used when the parameter is left out. \
         `required` means the call must give it. A `string` parameter with choices takes one \
         of them, quoted: `direction => 'both'`. An `expression` parameter takes an \
         expression over the edge table's columns: `weight => log10(1 + weight)`, or for \
         an `attribute` over the node table's. A `query` parameter takes a \
         subquery in parentheses. A `time` parameter takes a constant of the type of the edges' \
         times, and a `number or interval` parameter a length of time: `INTERVAL '10 minutes'`, or \
         a number where the times are numbers.\n\n\
         A `node ids` or `node id` parameter takes integers or strings: a list, a query of \
         one column, or one value. On a graph with integer ids, a string must be an integer, \
         such as `'7'`; floats (even `2.0`), booleans and dates are refused. On a graph with \
         string ids, an integer is taken as its string. A NULL, or an id not in the graph, \
         matches no node; a call that is given no node at all says so in a notice.\n\n\
         Every function of a graph also takes `exclude` and `exclude_edges`, to run on the graph with \
         some nodes or edges left out, without defining a second graph: \
         `connected_components(flights, exclude => (SELECT id FROM airports WHERE code = \
         'DEN'))`. An excluded node leaves the graph with every edge at it, as NetworkX's \
         `remove_nodes_from` removes it: it has no row in the result and counts toward \
         nothing, and a traversal neither reaches it nor starts from it. An excluded edge is a \
         stored row from its source to its destination, as `remove_edges_from` removes it; \
         every node stays. The call lines below leave the two out. To run a function once per \
         row of a table, as closing each hub in turn, call it in a `LATERAL` join: \
         `FROM hubs h, LATERAL connected_components(flights, exclude => h.id) c`.\n\n\
         Every algorithm and statistic, and `algorithms`, also takes `partition`, an \
         expression over the edge table such as a month column: the call runs once per \
         distinct non-NULL value, over only that value's edges and the nodes at their ends, \
         and each row starts with the value, in a column named after the edge column \
         (`partition` for any other expression): `pagerank(flights, weight => passengers, \
         partition => ym)`. The call lines below leave it out too.\n\n",
    );
    for (family, heading) in FAMILIES {
        let members: Vec<&serde_json::Value> = rows
            .iter()
            .filter(|row| text(row, "family") == family)
            .collect();
        if members.is_empty() {
            continue;
        }
        out.push_str(&format!("## {heading}\n\n"));
        let links: Vec<String> = members
            .iter()
            .map(|row| text(row, "name"))
            .map(|name| format!("[`{name}`](#{name})"))
            .collect();
        out.push_str(&links.join(" · "));
        out.push_str("\n\n");
        for row in members {
            out.push_str(&function_section(row));
        }
    }
    // Any family this page does not know yet still appears.
    let others: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|row| !FAMILIES.iter().any(|(f, _)| text(row, "family") == *f))
        .collect();
    if !others.is_empty() {
        out.push_str("## Other functions\n\n");
        for row in others {
            out.push_str(&function_section(row));
        }
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

fn function_section(row: &serde_json::Value) -> String {
    let name = text(row, "name");
    let mut out = format!("### {name}\n\n{}\n\n", text(row, "summary"));
    let params = list(row, "parameters");

    // The call, with every parameter at its default.
    let mut call = match text(row, "family") {
        "generator" => vec![],
        _ => vec!["graph".to_string()],
    };
    // Every function's exclusions are said once, above.
    let shown = |p: &&serde_json::Value| {
        !matches!(text(p, "name"), "exclude" | "exclude_edges" | "partition")
    };
    for p in params.iter().filter(shown) {
        let default = text(p, "default");
        call.push(format!(
            "{} => {}",
            text(p, "name"),
            if default == "required" {
                "…"
            } else {
                default
            }
        ));
    }
    if name != "algorithms" {
        out.push_str(&format!("```text\n{name}({})\n```\n\n", call.join(", ")));
    }

    if !params.is_empty() {
        out.push_str("| Parameter | Type | Default | Choices | Description |\n");
        out.push_str("|---|---|---|---|---|\n");
        for p in params {
            let choices: Vec<String> = list(p, "choices")
                .iter()
                .filter_map(|c| c.as_str())
                .map(|c| code(&format!("'{c}'")))
                .collect();
            // A numeric parameter's range (#416) follows what it does.
            let doc = match p.get("range").and_then(|r| r.as_str()) {
                Some(range) => format!("{} Must be {range}.", text(p, "doc")),
                None => text(p, "doc").to_string(),
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                code(text(p, "name")),
                cell(text(p, "type")),
                code(text(p, "default")),
                cell(&choices.join(", ")),
                cell(&doc),
            ));
        }
        out.push('\n');
    }

    let directions: Vec<String> = list(row, "directions")
        .iter()
        .filter_map(|d| d.as_str())
        .map(|d| code(&format!("'{d}'")))
        .collect();
    if !directions.is_empty() {
        out.push_str(&format!("**Directions:** {}\n\n", directions.join(", ")));
    }

    let outputs = list(row, "outputs");
    if !outputs.is_empty() {
        let mut columns: Vec<String> = Vec::new();
        let per_edge = ursa_engine::graph::functions::lookup(name)
            .is_some_and(ursa_engine::graph::functions::is_per_edge);
        let shape = match text(row, "family") {
            "algorithm" if per_edge => "One row per edge it finds: ",
            "algorithm" | "layout" => {
                columns.push(format!("{} (the node)", code("id")));
                "One row per node: "
            }
            "statistic" => "One row: ",
            _ => "",
        };
        for o in outputs {
            let nullable = if o.get("nullable").and_then(|n| n.as_bool()) == Some(true) {
                ", may be NULL"
            } else {
                ""
            };
            // A column that only some calls have says which.
            let condition = match text(o, "condition") {
                "" => String::new(),
                with => format!(", only {with}"),
            };
            columns.push(format!(
                "{} ({}{nullable}{condition})",
                code(text(o, "name")),
                text(o, "type")
            ));
        }
        out.push_str(&format!("**Returns:** {shape}{}\n\n", columns.join(", ")));
    }

    let networkx = text(row, "networkx");
    if !networkx.is_empty() {
        out.push_str(&format!("**NetworkX:** `{networkx}`\n\n"));
    }
    // DuckPGQ's names (#298), and the functions DuckPGQ has by Ursa's name.
    if row.get("duckpgq").and_then(|d| d.as_bool()) == Some(true) {
        let call = format!("`{name}(graph, vertex_table, edge_table)`");
        match text(row, "same_as") {
            "" => out.push_str(&format!(
                "**DuckPGQ:** {call}, with the same name and column.\n\n"
            )),
            ursa => out.push_str(&format!(
                "**DuckPGQ:** {call} is DuckPGQ's call; it runs [`{ursa}`](#{ursa}) with \
                 DuckPGQ's column name.\n\n"
            )),
        }
    }
    out
}
