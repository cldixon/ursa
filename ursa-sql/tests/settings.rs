//! `SHOW ursa.<setting>` and `SHOW ALL` with Ursa's settings, in the shape of
//! DataFusion's `SHOW <name>`.

use std::time::Duration;

use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::error::Result;
use datafusion::prelude::SessionContext;
use ursa_engine::database::OpenOptions;
use ursa_engine::user_message;
use ursa_sql::{execute, open_session, parse_sql_for};

/// Run `sql`; the last statement's schema and rows as CSV lines.
async fn run(ctx: &SessionContext, sql: &str) -> Result<(SchemaRef, Vec<String>)> {
    let mut out = None;
    for statement in parse_sql_for(ctx, sql)? {
        let frame = execute(ctx, statement).await?;
        let schema = SchemaRef::new(frame.schema().as_arrow().clone());
        let batches = frame.collect().await?;
        let options = FormatOptions::default();
        let mut lines = Vec::new();
        for batch in &batches {
            let formatters: Vec<_> = batch
                .columns()
                .iter()
                .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
                .collect();
            for row in 0..batch.num_rows() {
                let cells: Vec<_> = formatters
                    .iter()
                    .map(|f| f.value(row).to_string())
                    .collect();
                lines.push(cells.join(","));
            }
        }
        out = Some((schema, lines));
    }
    Ok(out.expect("a statement"))
}

async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)))
        .1
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    user_message(&run(ctx, sql).await.expect_err(sql))
}

/// What SHOW says of `ursa.index_storage_limit` without a database: just the
/// value, as for every other setting (#381).
const AUTO: &str = "auto";

#[tokio::test]
async fn show_an_ursa_setting() {
    let ctx = ursa_engine::new_session();
    let (schema, lines) = run(&ctx, "SHOW ursa.index_storage_limit").await.unwrap();
    assert_eq!(lines, [format!("ursa.index_storage_limit,{AUTO}")]);
    // The shape of DataFusion's own SHOW <name>.
    let (datafusion, _) = run(&ctx, "SHOW datafusion.execution.batch_size")
        .await
        .unwrap();
    assert_eq!(schema, datafusion);
    let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
    assert_eq!(names, ["name", "value"]);

    // It shows what SET set, for the session, named either way round in case.
    assert_eq!(
        rows(
            &ctx,
            "SET ursa.index_storage_limit = '512MiB'; SHOW ursa.index_storage_limit"
        )
        .await,
        ["ursa.index_storage_limit,512MiB"]
    );
    assert_eq!(
        rows(&ctx, "show URSA.Index_Storage_Limit").await,
        ["ursa.index_storage_limit,512MiB"]
    );
    assert_eq!(
        rows(
            &ctx,
            "SET ursa.index_storage_limit = 1048576; SHOW ursa.index_storage_limit"
        )
        .await,
        ["ursa.index_storage_limit,1MiB"]
    );
    // RESET, or 'auto', is the default again.
    assert_eq!(
        rows(
            &ctx,
            "RESET ursa.index_storage_limit; SHOW ursa.index_storage_limit"
        )
        .await,
        [format!("ursa.index_storage_limit,{AUTO}")]
    );
    rows(&ctx, "SET ursa.index_storage_limit = '1MiB'").await;
    assert_eq!(
        rows(
            &ctx,
            "SET ursa.index_storage_limit = 'auto'; SHOW ursa.index_storage_limit"
        )
        .await,
        [format!("ursa.index_storage_limit,{AUTO}")]
    );
    rows(&ctx, "SET ursa.index_storage_limit = 1048576").await;

    // VERBOSE adds the description, as DataFusion's does.
    let (schema, lines) = run(&ctx, "SHOW ursa.index_storage_limit VERBOSE")
        .await
        .unwrap();
    let (datafusion, _) = run(&ctx, "SHOW datafusion.execution.batch_size VERBOSE")
        .await
        .unwrap();
    assert_eq!(schema, datafusion);
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].starts_with(
            "ursa.index_storage_limit,1MiB,SET for this session. The most bytes of graph indexes"
        ),
        "{lines:?}"
    );
    rows(&ctx, "RESET ursa.index_storage_limit").await;
    let lines = rows(&ctx, "SHOW ursa.index_storage_limit VERBOSE").await;
    assert!(
        lines[0].starts_with(
            "ursa.index_storage_limit,auto,the default: in a database, 25% of the free space on \
             its disk, rounded down to a multiple of 4GiB, at least 4GiB, at most 64GiB. The \
             most bytes"
        ),
        "{lines:?}"
    );
}

/// `ursa.build_read_ahead` is `auto` until `SET`, takes a size, and a build
/// gives the same graph under any value (#385).
#[tokio::test]
async fn the_build_read_ahead_is_a_setting() {
    let ctx = ursa_engine::new_session();
    assert_eq!(
        rows(&ctx, "SHOW ursa.build_read_ahead").await,
        ["ursa.build_read_ahead,auto"]
    );
    rows(
        &ctx,
        "CREATE VIEW e AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (4, 1)) t(s, d); \
         CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY (d))",
    )
    .await;
    let degrees = "SELECT id, degree FROM degree(g, direction => 'both') ORDER BY id";
    let expected = rows(&ctx, degrees).await;
    assert_eq!(expected, ["1,3", "2,2", "3,2", "4,1"]);
    for value in ["'64MiB'", "0", "1", "'auto'"] {
        let set = format!("SET ursa.build_read_ahead = {value}");
        rows(&ctx, &set).await;
        // A new session builds the index anew under the setting.
        let fresh = ursa_engine::new_session();
        rows(
            &fresh,
            &format!(
                "{set}; CREATE VIEW e AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (4, 1)) \
                 t(s, d); CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (s) DESTINATION KEY \
                 (d))"
            ),
        )
        .await;
        assert_eq!(rows(&fresh, degrees).await, expected, "{value}");
    }
    assert_eq!(
        rows(
            &ctx,
            "SET ursa.build_read_ahead = '512MiB'; SHOW ursa.build_read_ahead"
        )
        .await,
        ["ursa.build_read_ahead,512MiB"]
    );
    assert_eq!(
        error(&ctx, "SET ursa.build_read_ahead = 'lots'").await,
        "'lots' is not a size; write bytes (1048576) or \
         a number with KiB, MiB, GiB or TiB (8GiB)"
    );
}

/// `ursa.result_cache` and `ursa.result_cache_limit` hold from the moment
/// they are set (URSA-99).
#[tokio::test]
async fn the_result_cache_obeys_its_settings_at_once() {
    let bytes = |ctx: &SessionContext| ursa_engine::graph::result_cache_stats(ctx).bytes;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("e.csv");
    std::fs::write(&file, "src,dst\n1,2\n2,3\n3,1\n").unwrap();
    let ctx = ursa_engine::new_session();
    rows(
        &ctx,
        &format!(
            "CREATE VIEW e AS SELECT * FROM '{}'; \
             CREATE PROPERTY GRAPH g EDGE TABLES (e SOURCE KEY (src) DESTINATION KEY (dst))",
            file.display()
        ),
    )
    .await;
    assert_eq!(
        rows(&ctx, "SHOW ursa.result_cache").await,
        ["ursa.result_cache,true"]
    );
    assert_eq!(
        rows(&ctx, "SHOW ursa.result_cache_limit").await,
        ["ursa.result_cache_limit,512MiB"]
    );
    for (off, on) in [
        ("SET ursa.result_cache = false", "RESET ursa.result_cache"),
        (
            "SET ursa.result_cache_limit = 0",
            "SET ursa.result_cache_limit = '1GiB'",
        ),
    ] {
        rows(&ctx, "SELECT * FROM pagerank(g)").await;
        let held = bytes(&ctx);
        assert!(held > 0);
        assert_eq!(
            rows(&ctx, "SELECT result_cache_bytes FROM describe(g)").await,
            [held.to_string()]
        );
        rows(&ctx, off).await;
        assert_eq!(bytes(&ctx), 0, "{off}");
        rows(&ctx, "SELECT * FROM pagerank(g)").await;
        assert_eq!(bytes(&ctx), 0, "{off}");
        rows(&ctx, on).await;
    }
    assert_eq!(
        error(&ctx, "SET ursa.result_cache_limit = 'lots'").await,
        "'lots' is not a size; write bytes (1048576) or \
         a number with KiB, MiB, GiB or TiB (8GiB)"
    );
}

#[tokio::test]
async fn unknown_ursa_settings_are_named() {
    let ctx = ursa_engine::new_session();
    assert_eq!(
        error(&ctx, "SHOW ursa.index_storage_limt").await,
        "'ursa.index_storage_limt' is not an Ursa setting; did you mean \
         'ursa.index_storage_limit'?"
    );
    assert_eq!(
        error(&ctx, "SHOW ursa.colour").await,
        "'ursa.colour' is not an Ursa setting. Ursa's settings are: ursa.index_storage_limit, ursa.notices, ursa.max_paths, ursa.build_read_ahead, ursa.graph_max_edges, ursa.index_layout, ursa.result_cache, ursa.result_cache_limit, ursa.remote_cache, ursa.remote_cache_limit, ursa.remote_metadata_ttl, ursa.relabel, ursa.subgraph_mask, ursa.id_output, ursa.match_kernels, ursa.pattern_expand"
    );
    // DataFusion's own SHOW is unchanged.
    assert_eq!(
        rows(&ctx, "SHOW datafusion.execution.batch_size").await,
        ["datafusion.execution.batch_size,8192"]
    );
    assert_eq!(
        error(&ctx, "SHOW nothing.here").await,
        "'nothing.here' is not a variable which can be viewed with 'SHOW'"
    );
}

#[tokio::test]
async fn show_all_lists_ursa_settings() {
    let ctx = ursa_engine::new_session();
    let (schema, all) = run(&ctx, "SHOW ALL").await.unwrap();
    let names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
    assert_eq!(names, ["name", "value"]);
    assert!(all.contains(&format!("ursa.index_storage_limit,{AUTO}")));
    assert!(
        all.iter().all(|l| !l.starts_with("index_storage_limit,")),
        "the setting is listed under its SET name only"
    );
    assert!(all.contains(&"datafusion.execution.batch_size,8192".to_string()));
    // Every row of df_settings, ordered by name.
    let settings = rows(&ctx, "SELECT count(*) FROM information_schema.df_settings").await;
    assert_eq!(settings, [all.len().to_string()]);
    let mut sorted = all.clone();
    sorted.sort();
    assert_eq!(all, sorted);

    rows(&ctx, "SET ursa.index_storage_limit = '2GiB'").await;
    assert!(rows(&ctx, "SHOW ALL")
        .await
        .contains(&"ursa.index_storage_limit,2GiB".to_string()));
    let (schema, verbose) = run(&ctx, "SHOW ALL VERBOSE").await.unwrap();
    assert_eq!(schema.fields().len(), 3);
    assert!(verbose.iter().any(
        |l| l.starts_with("ursa.index_storage_limit,2GiB,SET for this session. The most bytes")
    ));
}

/// In a session with a database, SET lasts for the session and is never
/// stored, writable or not, as in DuckDB and Postgres (#353). SHOW says the
/// limit in effect: the database's default, a share of the free space on its
/// disk, unless SET.
#[tokio::test]
async fn show_in_a_database_session() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("club.ursa");
    let options = OpenOptions {
        lock_timeout: Duration::from_millis(200),
        ..OpenOptions::default()
    };
    let ctx = open_session(&db, &options).await.unwrap();
    let default = ursa_engine::database::database(&ctx.state())
        .unwrap()
        .default_index_storage_limit();
    // The value is just the value (#381), a multiple of 4GiB.
    assert_eq!(default.bytes % (4 << 30), 0);
    let shown = format!(
        "ursa.index_storage_limit,{}",
        ursa_engine::options::ByteSize(default.bytes)
    );
    let limit = rows(&ctx, "SHOW ursa.index_storage_limit").await;
    assert_eq!(limit, std::slice::from_ref(&shown));
    // Where it comes from is in the description.
    let verbose = rows(&ctx, "SHOW ursa.index_storage_limit VERBOSE").await;
    assert!(
        verbose[0].starts_with(&format!("{shown},the default: ")),
        "{verbose:?}"
    );
    if default.free.is_some() {
        assert!(
            verbose[0].contains(&format!(
                " free on the disk of {} when it was opened, rounded down to a multiple of \
                 4GiB, at least 4GiB, at most 64GiB. The most bytes",
                db.display()
            )),
            "{verbose:?}"
        );
    }
    assert!(rows(&ctx, "SHOW ALL").await.contains(&limit[0]));
    assert_eq!(
        rows(
            &ctx,
            "SET ursa.index_storage_limit = '8GiB'; SHOW ursa.index_storage_limit"
        )
        .await,
        ["ursa.index_storage_limit,8GiB"]
    );
    rows(&ctx, "SET ursa.notices = 'off'").await;
    drop(ctx);
    // Nothing was stored: a later session has the defaults.
    assert!(!std::fs::read_to_string(&db).unwrap().contains("settings"));
    for read_only in [false, true] {
        let options = OpenOptions {
            read_only,
            ..options.clone()
        };
        let ctx = open_session(&db, &options).await.unwrap();
        let limit = rows(&ctx, "SHOW ursa.index_storage_limit").await;
        assert!(limit[0].starts_with(&shown), "{limit:?}");
        assert_eq!(rows(&ctx, "SHOW ursa.notices").await, ["ursa.notices,on"]);
        // A read-only session may SET too, for itself.
        rows(&ctx, "SET ursa.index_storage_limit = '1GiB'").await;
        rows(&ctx, "RESET ursa.index_storage_limit").await;
    }
    assert!(!std::fs::read_to_string(&db).unwrap().contains("settings"));
}

/// Unlike DataFusion's, a session has a memory limit from the start, and
/// `RESET` goes back to it (URSA-231).
#[cfg(any(target_os = "linux", target_vendor = "apple"))]
#[tokio::test]
async fn the_memory_limit_has_a_default_and_reset_brings_it_back() {
    let ctx = ursa_engine::new_session();
    let show = "SHOW datafusion.runtime.memory_limit";
    let default = rows(&ctx, show).await;
    assert!(!default[0].contains("unlimited"), "{default:?}");
    let set = rows(
        &ctx,
        &format!("SET datafusion.runtime.memory_limit = '37M'; {show}"),
    )
    .await;
    assert_eq!(set, ["datafusion.runtime.memory_limit,37M"]);
    let reset = format!("RESET datafusion.runtime.memory_limit; {show}");
    assert_eq!(rows(&ctx, &reset).await, default);
    // A setting next to it is DataFusion's to reset, and leaves it alone.
    let other = format!("RESET datafusion.runtime.max_temp_directory_size; {show}");
    assert_eq!(rows(&ctx, &other).await, default);
}
