use serde::{de::Expected, Deserialize};
use serde_derive::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Deserialize)]
struct Top {
    name: String,
    xbar: Vec<XBar>,
}

#[derive(Deserialize)]
struct XBar {
    name: String,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    name: String,
    inst_type: Option<String>,

    #[serde(rename = "type")]
    ty: String,

    #[serde(default)]
    #[serde(rename = "addr_range")]
    addr_ranges: Vec<AddrRange>,
}

fn deserialize_hex_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    use serde::de::{Error, Unexpected};
    let s = String::deserialize(d)?;
    if !s.starts_with("0x") {
        return Err(D::Error::invalid_value(Unexpected::Str(&s), &"A string starting with 0x"));
    }
    u32::from_str_radix(&s[2..], 16).map_err(D::Error::custom)
}

#[derive(Deserialize)]
struct AddrRange {
    base_addrs: BaseAddr,

    #[serde(deserialize_with = "deserialize_hex_u32")]
    size_byte: u32,
}

#[derive(Deserialize)]
struct BaseAddr {
    #[serde(deserialize_with = "deserialize_hex_u32")]
    hart: u32,
}

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let hjson = std::fs::read_to_string(&args[1]).unwrap();
    let top: Top = serde_hjson::from_str(&hjson).unwrap();
    for xbar in &top.xbar {
        println!("xbar {}", xbar.name);
        for node in &xbar.nodes {
            println!("  node {} ({})", node.name, node.ty);
            for arange in &node.addr_ranges {
                let start = arange.base_addrs.hart;
                println!("    arange {:#x} {:#x}", start, start + arange.size_byte)

            }
        }
    }
}
