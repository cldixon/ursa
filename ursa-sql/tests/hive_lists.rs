//! Hive partition columns for a list of files (URSA-155): `key=value`
//! directories in each file's path are columns, as DuckDB reads them and as a
//! directory read already gave them.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<String> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(pretty_format_batches(&batches).unwrap().to_string())
}

async fn ok(ctx: &SessionContext, sql: &str) -> String {
    run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)))
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(table) => panic!("{sql} should fail; it gave\n{table}"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

/// Three monthly CSV files under `root/t/year=…/month=…/`.
fn months(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for (year, month, rows) in [
        ("2025", "12", "src,dst\n1,2\n"),
        ("2026", "01", "src,dst\n2,3\n3,4\n"),
        ("2026", "02", "src,dst\n4,5\n5,6\n6,7\n"),
    ] {
        let dir = root.join(format!("t/year={year}/month={month}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("data.csv");
        std::fs::write(&file, rows).unwrap();
        files.push(file.display().to_string());
    }
    files
}

fn list(files: &[String]) -> String {
    let quoted: Vec<String> = files.iter().map(|f| format!("'{f}'")).collect();
    format!("[{}]", quoted.join(", "))
}

#[tokio::test]
async fn a_list_of_files_has_the_partition_columns_of_a_directory() {
    let dir = tempfile::tempdir().unwrap();
    let files = months(dir.path());
    let root = dir.path().join("t").display().to_string();
    let ctx = ursa_engine::new_session();
    let from_list = format!("read_csv({})", list(&files));
    let from_dir = format!("'{root}/'");
    let query = |from: &str| {
        format!(
            "SELECT year, month, count(*) AS n, sum(dst) AS d FROM {from} GROUP BY ALL \
             ORDER BY year, month"
        )
    };
    let got = ok(&ctx, &query(&from_list)).await;
    assert_eq!(got, ok(&ctx, &query(&from_dir)).await);
    assert!(got.contains("| 2026 | 02    | 3 | 18 |"), "{got}");
    // The same types as a directory read.
    let types = |from: &str| format!("SELECT arrow_typeof(year) AS t FROM {from} LIMIT 1");
    assert_eq!(
        ok(&ctx, &types(&from_list)).await,
        ok(&ctx, &types(&from_dir)).await
    );
    // A filter on a partition column compares as it does on a directory.
    let filtered = |from: &str| format!("SELECT sum(dst) AS d FROM {from} WHERE year = 2026");
    let got = ok(&ctx, &filtered(&from_list)).await;
    assert!(got.contains("| 25 |"), "{got}");
    assert_eq!(got, ok(&ctx, &filtered(&from_dir)).await);
    // One file with partitions, as DuckDB reads it.
    let one = ok(
        &ctx,
        &format!("SELECT year, month FROM read_csv('{}')", files[0]),
    )
    .await;
    assert!(one.contains("| 2025 | 12    |"), "{one}");
}

#[tokio::test]
async fn a_partition_filter_reads_only_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let files = months(dir.path());
    let ctx = ursa_engine::new_session();
    let plan = ok(
        &ctx,
        &format!(
            "EXPLAIN SELECT sum(dst) FROM read_csv({}) WHERE month = '01'",
            list(&files)
        ),
    )
    .await;
    assert!(plan.contains("month=01"), "{plan}");
    assert!(!plan.contains("month=12"), "{plan}");
    assert!(!plan.contains("month=02"), "{plan}");
    // A filter no file passes reads none.
    let none = ok(
        &ctx,
        &format!(
            "SELECT count(*) AS n FROM read_csv({}) WHERE year = '1999'",
            list(&files)
        ),
    )
    .await;
    assert!(none.contains("| 0 |"), "{none}");
}

#[tokio::test]
async fn hive_partitioning_turns_it_off_or_insists() {
    let dir = tempfile::tempdir().unwrap();
    let files = months(dir.path());
    let root = dir.path().join("t").display().to_string();
    let ctx = ursa_engine::new_session();
    for from in [
        format!("read_csv({}, hive_partitioning => false)", list(&files)),
        format!("read_csv('{root}/', hive_partitioning = false)"),
    ] {
        let e = err(&ctx, &format!("SELECT year FROM {from}")).await;
        assert!(e.contains("year"), "{e}");
        let n = ok(&ctx, &format!("SELECT count(*) AS n FROM {from}")).await;
        assert!(n.contains("| 6 |"), "{n}");
    }
    let plain = dir.path().join("plain.csv");
    std::fs::write(&plain, "src,dst\n1,2\n").unwrap();
    let e = err(
        &ctx,
        &format!(
            "SELECT * FROM read_csv(['{}', '{}'], hive_partitioning => true)",
            files[0],
            plain.display()
        ),
    )
    .await;
    assert!(e.contains("key=value directories"), "{e}");
    // Without the option, a list that does not share them reads as before.
    let n = ok(
        &ctx,
        &format!(
            "SELECT count(*) AS n FROM read_csv(['{}', '{}'])",
            files[0],
            plain.display()
        ),
    )
    .await;
    assert!(n.contains("| 2 |"), "{n}");
}

#[tokio::test]
async fn a_file_column_named_as_a_partition_wins() {
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("t/year=2026");
    std::fs::create_dir_all(&part).unwrap();
    std::fs::write(part.join("a.csv"), "year,dst\n1999,2\n").unwrap();
    let file = part.join("a.csv").display().to_string();
    let root = dir.path().join("t").display().to_string();
    let ctx = ursa_engine::new_session();
    for from in [format!("read_csv(['{file}'])"), format!("'{root}/'")] {
        let got = ok(&ctx, &format!("SELECT year FROM {from}")).await;
        assert!(got.contains("| 1999 |"), "{from}: {got}");
    }
}
