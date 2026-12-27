//! A query that is stopped stops: once its stream is dropped, its tasks end
//! (URSA-247).

use std::time::{Duration, Instant};

use futures::StreamExt;

/// Run `sql`'s last statement for `head`, drop it, and return how long its
/// tasks took to end: `None` if some were still running after `limit`.
fn time_to_stop(sql: &str, head: Duration, limit: Duration) -> Option<Duration> {
    // Fewer workers than the query has partitions: a task that never yields
    // holds a worker for good.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    // The waiting is this thread's own: the runtime's timers are driven by
    // its workers, which a task that never yields holds.
    let (frame, idle) = runtime.block_on(async {
        let ctx = ursa_engine::new_session();
        let mut statements = ursa_sql::parse_sql_for(&ctx, sql).unwrap();
        let last = statements.pop().unwrap();
        for statement in statements {
            ursa_sql::execute(&ctx, statement)
                .await
                .unwrap()
                .collect()
                .await
                .unwrap();
        }
        let frame = ursa_sql::execute(&ctx, last).await.unwrap();
        (frame, runtime.metrics().num_alive_tasks())
    });
    let query = runtime.spawn(async move {
        let mut stream = frame.execute_stream().await.unwrap();
        while let Some(batch) = stream.next().await {
            batch.unwrap();
        }
    });
    std::thread::sleep(head);
    assert!(!query.is_finished(), "{sql} finished before it was stopped");
    let dropped = Instant::now();
    query.abort();
    let stopped = loop {
        if runtime.metrics().num_alive_tasks() <= idle {
            break Some(dropped.elapsed());
        }
        if dropped.elapsed() > limit {
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // The tasks that did not stop are left behind, not waited for.
    runtime.shutdown_background();
    stopped
}

/// `sql` would run for hours; stopped after a second, it is gone soon after.
#[track_caller]
fn assert_stops(sql: &str) {
    // Generous for an unoptimized build on a busy machine: before the fix
    // these never stopped.
    let limit = Duration::from_secs(30);
    let stopped = time_to_stop(sql, Duration::from_secs(1), limit);
    assert!(
        stopped.is_some(),
        "still running {limit:?} after it was stopped: {sql}"
    );
}

#[test]
fn a_stopped_scan_stops() {
    assert_stops("SELECT sum(value) FROM range(0, 100000000000)");
}

#[test]
fn a_stopped_cross_join_stops() {
    // The issue's shell test: few rows held, each batch read gives many.
    assert_stops(
        "SELECT count(*) FROM generate_series(1, 100000000000) a
         CROSS JOIN generate_series(1, 10) b",
    );
    // Many rows held.
    assert_stops("SELECT count(*) FROM range(3000000) a(x) CROSS JOIN range(3000000) b(y)");
}

#[test]
fn a_stopped_join_on_a_condition_stops() {
    // The issue's query: one pair in seven matches.
    assert_stops(
        "SELECT count(*) FROM range(3000000) a(x), range(3000000) b(y) WHERE x * y % 7 = 3",
    );
}

#[test]
fn a_stopped_join_stops_though_no_rows_match() {
    // Nothing matches, so the join gives no batch to count.
    assert_stops("SELECT count(*) FROM range(3000000) a(x), range(3000000) b(y) WHERE x * y = -1");
    assert_stops(
        "SELECT count(*) FROM range(3000000) a(x) LEFT JOIN range(3000000) b(y) ON x * y = -1",
    );
    assert_stops(
        "SELECT count(*) FROM range(3000000) a(x)
         WHERE NOT EXISTS (SELECT 1 FROM range(3000000) b(y) WHERE x * y = -1)",
    );
}

/// The one value `sql` returns.
async fn value(ctx: &datafusion::prelude::SessionContext, sql: &str) -> String {
    let statement = ursa_sql::parse_sql_for(ctx, sql).unwrap().pop().unwrap();
    let batches = ursa_sql::execute(ctx, statement)
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    let text = datafusion::arrow::util::pretty::pretty_format_batches(&batches)
        .unwrap()
        .to_string();
    if sql.starts_with("EXPLAIN") {
        return text;
    }
    let row = text.lines().nth(3).unwrap_or_default();
    row.trim_matches('|').trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_join_run_in_turns_gives_the_same_rows() {
    let ctx = ursa_engine::new_session();
    // 100 million comparisons, which is some tens of turns. A pair
    // matches where y is one of the last nine and x is below y - 19990:
    // 1 + 2 + … + 9 pairs, of nine rows on each side.
    let on = "FROM range(5000) a(x) {} JOIN range(20000) b(y) ON x < y - 19990";
    for (kind, rows) in [
        ("INNER", 45),
        ("LEFT", 45 + 5000 - 9),
        ("RIGHT", 45 + 20000 - 9),
        ("FULL", 45 + 5000 - 9 + 20000 - 9),
    ] {
        let sql = format!("SELECT count(*) {}", on.replace("{}", kind));
        assert_eq!(value(&ctx, &sql).await, rows.to_string(), "{sql}");
    }
    // The sums say which rows: x is 0 to 8, k times for the k-th from last.
    let sql = format!(
        "SELECT sum(x) || ' ' || sum(y) {}",
        on.replace("{}", "INNER")
    );
    let xs: i64 = (0..9).map(|x| x * (9 - x)).sum();
    let ys: i64 = (1..=9).map(|k| k * (19990 + k)).sum();
    assert_eq!(value(&ctx, &sql).await, format!("{xs} {ys}"));
    for (not, rows) in [("", 9), ("NOT ", 5000 - 9)] {
        let sql = format!(
            "SELECT count(*) FROM range(5000) a(x)
             WHERE {not}EXISTS (SELECT 1 FROM range(20000) b(y) WHERE x < y - 19990)"
        );
        assert_eq!(value(&ctx, &sql).await, rows.to_string(), "{sql}");
    }
}

#[tokio::test]
async fn a_plan_shows_the_join_as_it_was() {
    let ctx = ursa_engine::new_session();
    let sql = "SELECT count(*) FROM range(5000) a(x) JOIN range(20000) b(y) ON x < y - 19990";
    let plan = value(&ctx, &format!("EXPLAIN {sql}")).await;
    assert!(
        plan.contains("NestedLoopJoinExec: join_type=Inner"),
        "{plan}"
    );
    assert!(!plan.contains("Watched"), "{plan}");
    // Its measurements are the join's.
    let plan = value(&ctx, &format!("EXPLAIN ANALYZE {sql}")).await;
    let join = plan
        .lines()
        .find(|line| line.contains("NestedLoopJoinExec"))
        .unwrap_or_else(|| panic!("{plan}"));
    assert!(join.contains("output_rows=45"), "{plan}");
}
