//! `haversine(lat1, lon1, lat2, lon2)`: great-circle distance in kilometres
//! on a sphere of radius 6371.0088 km (URSA-134).

use datafusion::arrow::array::{Array, Float64Array};
use datafusion::prelude::SessionContext;

const R: f64 = 6371.0088;

/// The one-column `DOUBLE` result of `sql`, NULLs as `None`.
async fn column(ctx: &SessionContext, sql: &str) -> Vec<Option<f64>> {
    let batches = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    for b in batches {
        let c = b
            .column(0)
            .as_any()
            .downcast_ref::<Float64Array>()
            .unwrap_or_else(|| panic!("{sql}: not a DOUBLE: {:?}", b.schema()));
        out.extend((0..c.len()).map(|i| (!c.is_null(i)).then(|| c.value(i))));
    }
    out
}

async fn one(ctx: &SessionContext, sql: &str) -> Option<f64> {
    let c = column(ctx, sql).await;
    assert_eq!(c.len(), 1, "{sql}");
    c[0]
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    let r = match ctx.sql(sql).await {
        Ok(df) => df.collect().await.map(|_| ()),
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => panic!("{sql} should fail"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

fn close(got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "got {got}, want {want} ± {tol}");
}

#[tokio::test]
async fn known_distances() {
    let ctx = ursa_engine::new_session();
    // Rosetta Code's haversine task: Nashville BNA to Los Angeles LAX,
    // 2887.2599506071106 km on a sphere of 6372.8 km; scaled to ours.
    let bna_lax = one(&ctx, "SELECT haversine(36.12, -86.67, 33.94, -118.40)").await;
    close(bna_lax.unwrap(), 2887.2599506071106 * R / 6372.8, 1e-9);
    // JFK to LAX, about 2470 statute miles (3974 km) on the sphere.
    let jfk_lax = one(
        &ctx,
        "SELECT haversine(40.6413, -73.7781, 33.9416, -118.4085)",
    )
    .await;
    close(jfk_lax.unwrap(), 3974.34, 0.01);
    // One degree of longitude on the equator.
    let deg = one(&ctx, "SELECT haversine(0, 0, 0, 1)").await.unwrap();
    close(deg, R * std::f64::consts::PI / 180.0, 1e-9);
    // Symmetric, and across the antimeridian the short way round.
    let back = one(&ctx, "SELECT haversine(33.94, -118.40, 36.12, -86.67)").await;
    close(back.unwrap(), bna_lax.unwrap(), 1e-9);
    let wrap = one(&ctx, "SELECT haversine(0, 179.5, 0, -179.5)").await;
    close(wrap.unwrap(), deg, 1e-9);
}

#[tokio::test]
async fn identical_points_and_antipodes() {
    let ctx = ursa_engine::new_session();
    assert_eq!(
        one(&ctx, "SELECT haversine(51.47, -0.4543, 51.47, -0.4543)").await,
        Some(0.0)
    );
    let half = R * std::f64::consts::PI;
    for sql in [
        "SELECT haversine(0, 0, 0, 180)",
        "SELECT haversine(90, 0, -90, 0)",
        "SELECT haversine(10, 20, -10, -160)",
        "SELECT haversine(-33.9, 151.2, 33.9, -28.8)",
    ] {
        let d = one(&ctx, sql).await.unwrap();
        assert!(d.is_finite() && d <= half + 1e-9, "{sql}: {d}");
        close(d, half, 1e-3);
    }
}

#[tokio::test]
async fn nulls_and_types() {
    let ctx = ursa_engine::new_session();
    assert_eq!(one(&ctx, "SELECT haversine(NULL, 0, 0, 0)").await, None);
    assert_eq!(
        one(&ctx, "SELECT haversine(0, 0, 0, CAST(NULL AS DOUBLE))").await,
        None
    );
    // A column with NULLs: only those rows are NULL.
    let got = column(
        &ctx,
        "SELECT haversine(lat, 0, 0, lon) FROM (VALUES \
           (CAST(0 AS DOUBLE), CAST(1 AS INT)), (NULL, 1), (0, NULL), (0, 0)) t(lat, lon)",
    )
    .await;
    assert_eq!(got.len(), 4);
    assert!(got[0].is_some() && got[1].is_none() && got[2].is_none());
    assert_eq!(got[3], Some(0.0));
    // Integers, decimals and floats all work.
    let d = one(
        &ctx,
        "SELECT haversine(CAST(0 AS TINYINT), 0.0, CAST(0 AS FLOAT), CAST(1 AS BIGINT))",
    )
    .await;
    close(d.unwrap(), R * std::f64::consts::PI / 180.0, 1e-9);
}

#[tokio::test]
async fn refusals() {
    let ctx = ursa_engine::new_session();
    let m = err(&ctx, "SELECT haversine(-118.40, 33.94, 36.12, -86.67)").await;
    assert!(m.contains("latitude -118.4 is beyond ±90 degrees"), "{m}");
    let m = err(&ctx, "SELECT haversine(0, 0, 91, 0)").await;
    assert!(m.contains("latitude 91 is beyond ±90"), "{m}");
    let m = err(&ctx, "SELECT haversine(0, 0, 1)").await;
    assert!(m.contains("haversine takes four numbers"), "{m}");
    let m = err(&ctx, "SELECT haversine('a', 0, 1, 2)").await;
    assert!(m.contains("haversine takes four numbers"), "{m}");
    // A longitude may be any number.
    let d = one(&ctx, "SELECT haversine(0, 360, 0, 1)").await.unwrap();
    close(d, R * std::f64::consts::PI / 180.0, 1e-9);
}
