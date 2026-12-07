//! Builds libopus from `libopus/`, using the file lists its own makefiles
//! keep, in its portable float configuration (no SIMD, no run-time CPU
//! detection), with whatever C compiler `cc` finds for the target.

use std::{fs, path::Path};

fn sources(makefile: &str, groups: &[&str]) -> Vec<String> {
    let text = fs::read_to_string(Path::new("libopus").join(makefile)).expect("libopus makefile");
    let text = text.replace("\r\n", "\n").replace("\\\n", " ");
    let mut files = Vec::new();
    for line in text.lines() {
        let Some((name, list)) = line.split_once('=') else { continue };
        if groups.contains(&name.trim()) {
            files.extend(list.split_whitespace().map(|file| format!("libopus/{file}")));
        }
    }
    files
}

fn main() {
    println!("cargo:rerun-if-changed=libopus");
    let mut files = sources("celt_sources.mk", &["CELT_SOURCES"]);
    files.extend(sources("silk_sources.mk", &["SILK_SOURCES", "SILK_SOURCES_FLOAT"]));
    files.extend(sources("opus_sources.mk", &["OPUS_SOURCES", "OPUS_SOURCES_FLOAT"]));
    let mut build = cc::Build::new();
    build
        .files(&files)
        .include("libopus/include")
        .include("libopus/celt")
        .include("libopus/silk")
        .include("libopus/silk/float")
        .include("libopus/src")
        .define("OPUS_BUILD", None)
        // MSVC has no variable-length arrays.
        .define(
            if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") { "USE_ALLOCA" } else { "VAR_ARRAYS" },
            None,
        )
        .define("HAVE_LRINTF", None)
        .define("HAVE_LRINT", None)
        .define("ENABLE_HARDENING", None)
        .define("PACKAGE_VERSION", "\"1.5.2\"")
        .warnings(false)
        .opt_level(2);
    // The PS5's libc has no __memcpy_chk and friends.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        build.flag("-U_FORTIFY_SOURCE").define("_FORTIFY_SOURCE", "0");
    }
    build.compile("opus");
}
