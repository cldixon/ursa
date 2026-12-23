//! Print what a segment file says about itself: its header, its section
//! directory and its metadata. With no argument, it writes the three-node
//! example of the specification (`design/graph-index-format.md`, "A worked
//! example") and prints that, with a hex dump of its first bytes.
//!
//! ```bash
//! cargo run -p ursa-format --example inspect             # the spec's example
//! cargo run -p ursa-format --example inspect -- file.ugi # any segment file
//! ```

use ursa_format::graph::Csr;
use ursa_format::header::{hex, Header};
use ursa_format::keys::Keys;
use ursa_format::writer::{write_base, BaseInput, EdgeTable, NodeGroup, WriteOptions};

/// The specification's example: three people; 10 follows 20 and 30.
fn example() -> Vec<u8> {
    let out = Csr::from_edges(3, &[(0, 1), (0, 2)]).expect("a valid graph");
    let inc = out.transpose();
    write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "person".into(),
                keys: Keys::Int(vec![10, 20, 30]),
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
        &WriteOptions {
            // The worked example's bytes name a fixed writer (section 4.15).
            writer: Some("ursa-format 0.16.0-dev".into()),
            ..WriteOptions::default()
        },
    )
    .expect("a valid segment")
}

fn dump(bytes: &[u8], from: usize, to: usize) {
    for (i, row) in bytes[from..to.min(bytes.len())].chunks(16).enumerate() {
        let hexes: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
        let text: String = row
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("{:06x}  {:<47}  {text}", from + 16 * i, hexes.join(" "));
    }
}

fn main() {
    let path = std::env::args().nth(1);
    let bytes = match &path {
        Some(p) => std::fs::read(p).expect("the file is readable"),
        None => example(),
    };
    let h = match Header::decode(&bytes) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("version           {}.{}", h.major, h.minor);
    println!("header length     {}", h.header_len);
    println!(
        "feature bits      incompatible {:#x}, compatible {:#x}",
        h.incompat, h.compat
    );
    println!("file length       {}", h.file_len);
    println!("prelude length    {}", h.prelude_len);
    println!("open length       {}", h.open_len);
    println!("file id           {}", hex(&h.file_id));
    println!(
        "CRC-32 of file    {:08x}",
        ursa_format::header::crc32(&bytes)
    );
    println!("sections          {}", h.n_sections);
    let sections = match h.decode_directory(&bytes) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("\n  #  tag   offset      length      count       width  crc32");
    for (i, s) in sections.iter().enumerate() {
        println!(
            "{i:>3}  {}  {:<10}  {:<10}  {:<10}  {:<5}  {:08x}",
            String::from_utf8_lossy(&s.tag),
            s.offset,
            s.len,
            s.count,
            s.width,
            s.crc
        );
    }
    if let Some(meta) = sections.iter().find(|s| &s.tag == b"META") {
        let json = &bytes[meta.offset as usize..(meta.offset + meta.len) as usize];
        println!("\nmetadata\n{}", String::from_utf8_lossy(json));
    }
    if path.is_none() {
        println!("\nheader and section directory");
        dump(&bytes, 0, h.directory_range().end);
        for (i, s) in sections.iter().enumerate().skip(1) {
            println!("\nsection {i} ({})", String::from_utf8_lossy(&s.tag));
            dump(&bytes, s.offset as usize, (s.offset + s.len) as usize);
        }
        println!("\nfooter");
        dump(&bytes, bytes.len() - 16, bytes.len());
    }
}
