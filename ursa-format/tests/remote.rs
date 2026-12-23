//! The remote source over a real socket: a tiny HTTP/1.1 server that
//! answers `HEAD` and single-range `GET`s, as an object store or a CDN does.

#![cfg(feature = "remote")]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ursa_format::graph::Csr;
use ursa_format::io::{RangeSource, Session};
use ursa_format::keys::{KeyRef, Keys};
use ursa_format::remote::RemoteSource;
use ursa_format::segment::{OpenOptions, Segment};
use ursa_format::view::{Direction, OneHopQuery, View};
use ursa_format::writer::{write_base, BaseInput, EdgeTable, NodeGroup, WriteOptions};

/// Serve `files` (name, bytes) on a local port; returns the base URL and a
/// count of the range GETs answered.
fn serve(files: Vec<(String, Vec<u8>)>) -> (String, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let gets = Arc::new(AtomicU64::new(0));
    let count = Arc::clone(&gets);
    let files = Arc::new(files);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let files = Arc::clone(&files);
            let count = Arc::clone(&count);
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut out = stream;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let path = parts.next().unwrap_or("").to_string();
                    let mut range: Option<(u64, u64)> = None;
                    loop {
                        let mut h = String::new();
                        reader.read_line(&mut h).unwrap();
                        let h = h.trim_end();
                        if h.is_empty() {
                            break;
                        }
                        if let Some(v) = h
                            .to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_string)
                        {
                            let (a, b) = v.split_once('-').unwrap();
                            range = Some((a.parse().unwrap(), b.parse().unwrap()));
                        }
                    }
                    let name = path.trim_start_matches('/');
                    let Some((_, body)) = files.iter().find(|(n, _)| n == name) else {
                        write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").unwrap();
                        continue;
                    };
                    let len = body.len() as u64;
                    let head = "ETag: \"x\"\r\nLast-Modified: Mon, 21 Dec 2026 00:00:00 GMT\r\n";
                    match (method.as_str(), range) {
                        ("HEAD", _) => {
                            write!(
                                out,
                                "HTTP/1.1 200 OK\r\n{head}Content-Length: {len}\r\n\r\n"
                            )
                            .unwrap();
                        }
                        ("GET", Some((a, b))) if a < len => {
                            count.fetch_add(1, Ordering::Relaxed);
                            let b = b.min(len - 1);
                            write!(
                                out,
                                "HTTP/1.1 206 Partial Content\r\n{head}Content-Range: bytes {a}-{b}/{len}\r\nContent-Length: {}\r\n\r\n",
                                b - a + 1
                            )
                            .unwrap();
                            out.write_all(&body[a as usize..=b as usize]).unwrap();
                        }
                        _ => {
                            write!(
                                out,
                                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n"
                            )
                            .unwrap();
                        }
                    }
                    out.flush().unwrap();
                }
            });
        }
    });
    (url, gets)
}

fn small_graph() -> Vec<u8> {
    // A ring of 2,000 people, each following the next three.
    let n = 2000u32;
    let edges: Vec<(u32, u32)> = (0..n)
        .flat_map(|v| (1..=3).map(move |d| (v, (v + d) % n)))
        .collect();
    let out = Csr::from_edges(n, &edges).unwrap();
    let inc = out.transpose();
    write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "person".into(),
                keys: Keys::Int((0..i64::from(n)).map(|i| i * 10).collect()),
            }],
            dead: vec![],
            edge_tables: vec![EdgeTable {
                name: "follows".into(),
                source: "person".into(),
                destination: "person".into(),
                out: &out,
                in_: Some(&inc),
                columns: vec![],
            }],
            columns: vec![],
        },
        &WriteOptions::default(),
    )
    .unwrap()
}

#[test]
fn ranges_past_the_end_come_back_short() {
    let (url, _) = serve(vec![("f".into(), (0..100u8).collect())]);
    let src = RemoteSource::open(&format!("{url}/f")).unwrap();
    assert_eq!(src.len(), 100);
    let got = src.read_ranges(&[0..4, 98..120, 100..110, 5..5]).unwrap();
    assert_eq!(got[0], vec![0, 1, 2, 3]);
    assert_eq!(got[1], vec![98, 99]);
    assert!(got[2].is_empty());
    assert!(got[3].is_empty());
}

#[test]
fn a_one_hop_over_http_takes_the_rounds_it_takes_in_memory() {
    let bytes = small_graph();
    let (url, gets) = serve(vec![("g.ugi".into(), bytes.clone())]);
    let mut remote = Session::new();
    let file = remote.add_file(RemoteSource::open(&format!("{url}/g.ugi")).unwrap());
    let mut local = Session::new();
    let local_file = local.add_file(ursa_format::io::MemSource::new(bytes));
    let mut results = Vec::new();
    for (session, file) in [(&remote, file), (&local, local_file)] {
        let seg = session
            .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
            .unwrap();
        let view = View::single(seg).unwrap();
        let t = view.edge_table("follows").unwrap();
        let before = session.stats();
        let hop = session
            .run(|ctx| {
                view.one_hop(
                    ctx,
                    &OneHopQuery {
                        vertex_table: "person",
                        key: KeyRef::Int(19_990),
                        edge_table: t,
                        dir: Direction::Out,
                        with_keys: true,
                        column: None,
                        edge_column: None,
                    },
                )
            })
            .unwrap()
            .unwrap();
        results.push((
            hop.neighbors.clone(),
            hop.keys.clone(),
            session.stats().since(&before),
        ));
    }
    assert_eq!(results[0].0, results[1].0);
    assert_eq!(results[0].1, results[1].1);
    assert_eq!(results[0].2.rounds, results[1].2.rounds);
    assert_eq!(results[0].2.requests, results[1].2.requests);
    assert_eq!(results[0].2.bytes, results[1].2.bytes);
    assert_eq!(gets.load(Ordering::Relaxed), remote.stats().requests);
}
