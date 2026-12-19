use std::fmt::Write as _;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/settings.rc");
    println!("cargo:rerun-if-changed=res/resource.h");
    println!("cargo:rerun-if-changed=res/app.manifest");
    embed_resource::compile("res/app.rc", embed_resource::NONE).manifest_required().unwrap();
    generate_resource_ids();
    limit_import_search_to_system32();
    mark_cet_compatible();
}

/// exe に CET シャドウスタック互換のフラグを付ける（`/CETCOMPAT`）。対応した CPU と Windows（10 2004 以降）では、関数の
/// 戻り先を CPU が別に記録して確かめ、書き換えられていればプロセスを終える。
fn mark_cet_compatible() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/CETCOMPAT");
    }
}

/// exe が静的に import する DLL（KnownDLLs に無い winhttp.dll など）を、system32 だけから探させる
/// （`/DEPENDENTLOADFLAG:0x800` = `LOAD_LIBRARY_SEARCH_SYSTEM32`。Windows 10 1607 以降で効く）。既定では exe と同じ
/// フォルダが先に探されるので、そこに同じ名前の DLL が置かれていると、それが読まれる（例えば、ダウンロードのフォルダに
/// 置かれていた DLL の隣へ zip を展開して起動した場合）。
fn limit_import_search_to_system32() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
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
