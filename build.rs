use std::fmt::Write as _;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/settings.rc");
    println!("cargo:rerun-if-changed=res/resource.h");
    println!("cargo:rerun-if-changed=res/app.manifest");
    embed_resource::compile("res/app.rc", embed_resource::NONE).manifest_required().unwrap();
    generate_resource_ids();
}

/// `res/resource.h` の `#define 名前 数` から、Rust の定数（`OUT_DIR/resource_ids.rs`）を作る（ID の元は
/// resource.h。`src/settings.rs` が `include!` する）。
fn generate_resource_ids() {
    let header = std::fs::read_to_string("res/resource.h").expect("cannot read res/resource.h");
    let mut out = String::from("// build.rs generates this from res/resource.h. Do not edit.\n");
    for line in header.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("#define") {
            continue;
        }
        let (Some(name), Some(value), None) = (words.next(), words.next(), words.next()) else {
            panic!("write each #define in res/resource.h as `#define NAME NUMBER`: {line}");
        };
        let value: i32 = value.parse().unwrap_or_else(|_| panic!("not a number in res/resource.h: {line}"));
        writeln!(out, "#[allow(dead_code)]\npub const {name}: i32 = {value};").unwrap();
    }
    let path = Path::new(&std::env::var("OUT_DIR").unwrap()).join("resource_ids.rs");
    std::fs::write(path, out).unwrap();
}
