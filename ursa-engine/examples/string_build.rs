//! How long a graph index takes to build from a Parquet edge list of string
//! ids, and how many cores and how much memory the build takes (URSA-70).
//!
//! `write` makes a synthetic edge list shaped like a social graph's: ids of
//! the form `did:plc:` and 24 letters (32 bytes, as on Bluesky), about 16
//! edges a node, in several zstd files of several row groups each, with
//! enough distinct ids per row group that most pages fall back from
//! dictionary to plain encoding, as a large graph's do.
//!
//! `build` times one index build (`count(*) FROM degree(g)`) in a fresh
//! session and prints its wall time, the CPU time the process took over it
//! and so the cores it kept busy, and the process's peak resident memory.
//! The build's phase notices (`ursa.notices = 'all'`) go to stderr. Run each
//! build in a process of its own, so the peak is that build's.
//!
//! ```sh
//! cargo run --release -p ursa-engine --example string_build -- write DIR [ROWS] [FILES]
//! cargo run --release -p ursa-engine --example string_build -- build DIR [PARTITIONS]
//! ```
//!
//! `ROWS` defaults to 40 million, `FILES` to 4, `PARTITIONS` (the session's
//! `target_partitions`) to the cores. Linux only for the CPU time and memory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use datafusion::arrow::array::{ArrayRef, Int64Array, StringArray};
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::TableReference;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::basic::{Compression, ZstdLevel};
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::prelude::SessionConfig;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};

const ROW_GROUP: usize = 1 << 20;
const BATCH: usize = 1 << 16;

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// The id of node `n`: `did:plc:` and 24 base-32 letters.
fn did(n: u64) -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut a, mut b) = (splitmix(n), splitmix(n ^ 0x5555));
    let mut id = String::with_capacity(32);
    id.push_str("did:plc:");
    for i in 0..24 {
        let word = if i < 12 { &mut a } else { &mut b };
        id.push(LETTERS[(*word & 31) as usize] as char);
        *word >>= 5;
    }
    id
}

fn write(dir: &Path, rows: u64, files: u64) {
    std::fs::create_dir_all(dir).unwrap();
    let nodes = (rows / 16).max(1);
    let schema = Arc::new(Schema::new(vec![
        Field::new("src", DataType::Utf8, false),
        Field::new("dst", DataType::Utf8, false),
    ]));
    let props = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::try_new(1).unwrap()))
        .set_max_row_group_row_count(Some(ROW_GROUP))
        .build();
    let started = Instant::now();
    let per_file = rows.div_ceil(files);
    for f in 0..files {
        let path = dir.join(format!("edges_{f:02}.parquet"));
        let out = std::fs::File::create(&path).unwrap();
        let mut writer = ArrowWriter::try_new(out, schema.clone(), Some(props.clone())).unwrap();
        let (start, end) = (f * per_file, ((f + 1) * per_file).min(rows));
        let mut row = start;
        while row < end {
            let n = (end - row).min(BATCH as u64);
            // A skewed source (a few accounts follow many) and a skewed
            // destination (a few are followed by many).
            let skew = |r: u64, salt: u64| {
                let x = splitmix(r ^ salt) % nodes;
                let y = splitmix(r.wrapping_mul(31) ^ salt) % nodes;
                x.min(y)
            };
            let src: StringArray = (row..row + n).map(|r| Some(did(skew(r, 1)))).collect();
            let dst: StringArray = (row..row + n).map(|r| Some(did(skew(r, 2)))).collect();
            let batch = RecordBatch::try_new(
                schema.clone(),
                vec![Arc::new(src) as ArrayRef, Arc::new(dst) as ArrayRef],
            )
            .unwrap();
            writer.write(&batch).unwrap();
            row += n;
        }
        writer.close().unwrap();
    }
    let bytes: u64 = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    println!(
        "wrote {rows} edges over {nodes} nodes in {files} files ({:.0} MiB) in {:.1} s",
        bytes as f64 / (1 << 20) as f64,
        started.elapsed().as_secs_f64()
    );
}

/// User and system CPU time of this process so far, in seconds.
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // The fields after the command name, which is in parentheses.
    let after = stat.rsplit(')').next().unwrap_or("");
    let fields: Vec<&str> = after.split_whitespace().collect();
    let ticks = |i: usize| {
        fields
            .get(i)
            .and_then(|f| f.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    // utime and stime are fields 14 and 15 of the whole line: 12 and 13 here.
    (ticks(11) + ticks(12)) / 100.0
}

/// The process's peak resident memory, in MiB.
fn peak_rss_mib() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find(|l| l.starts_with("VmHWM:"))
        .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
        .map_or(0.0, |kib| kib / 1024.0)
}

async fn build(dir: &Path, partitions: Option<usize>) {
    let mut config = SessionConfig::new();
    if let Some(p) = partitions {
        config = config.with_target_partitions(p);
    }
    let partitions = config.target_partitions();
    let ctx = ursa_engine::new_session_with_config(config);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(|notice: &str| eprintln!("ursa: {notice}"))),
    );
    ctx.sql("SET ursa.notices = 'all'")
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    let glob = format!("{}/*.parquet", dir.display());
    ctx.sql(&format!(
        "CREATE VIEW edges AS SELECT src, dst FROM '{glob}'"
    ))
    .await
    .unwrap()
    .collect()
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("edges"), "src", "dst"),
        vertices: None,
    });
    let (cpu, started) = (cpu_seconds(), Instant::now());
    let out = ctx
        .sql("SELECT count(*) FROM degree(g)")
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    let wall = started.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - cpu;
    let nodes = out[0]
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .value(0);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!(
        "{cores} cores, target_partitions {partitions}: built the index of {nodes} nodes in \
         {wall:.2} s wall, {cpu:.2} s CPU ({:.2} cores busy); peak RSS {:.0} MiB",
        cpu / wall,
        peak_rss_mib()
    );
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "usage: string_build write DIR [ROWS] [FILES] | build DIR [PARTITIONS]";
    let mode = args.next().expect(usage);
    let dir = PathBuf::from(args.next().expect(usage));
    match mode.as_str() {
        "write" => {
            let rows = args.next().map_or(40_000_000, |a| a.parse().expect(usage));
            let files = args.next().map_or(4, |a| a.parse().expect(usage));
            write(&dir, rows, files);
        }
        "build" => {
            let partitions = args.next().map(|a| a.parse().expect(usage));
            build(&dir, partitions).await;
        }
        _ => panic!("{usage}"),
    }
}
