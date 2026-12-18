//! The figure libraries this binary carries: Vega, the Vega-Lite compiler lowered for Boa, and
//! Vega's expression interpreter, embedded brotli compressed by `build.rs` and decoded once per
//! process.
//!
//! Nothing is fetched at build or run time. The bytes are the vendored files in
//! `figure/lib`, pinned by version, npm integrity and SHA-256 in `figure/lib/pin.json` and
//! checked by `scripts/check-vendored-figure-libraries.sh`. Which files are embedded is decided
//! in `build.rs`, and only what a binary uses is listed there.

use std::borrow::Cow;
use std::sync::OnceLock;

/// Vega 6 (`vega/build/vega.js`, the published unminified build: the minified one makes Boa
/// panic). It defines the global `vega`.
pub const VEGA: &str = "vega";
/// The Vega-Lite compiler (`vega-lite/vega-lite.es2020.min.js`), lowered to es2020 because Boa
/// throws a false "uninitialized binding" error on the published class fields. It defines
/// `vegaLite` and reads the `vega` global.
pub const VEGA_LITE: &str = "vega-lite";
/// Vega's expression interpreter (`vega-interpreter/vega-interpreter.min.js`), so expressions
/// run without `new Function`. It defines `vegaInterpreter` and reads the `vega` global.
pub const VEGA_INTERPRETER: &str = "vega-interpreter";

/// One embedded library.
struct Embedded {
    /// The name [`text`] takes.
    name: &'static str,
    /// The vendored file under `figure/lib` it was made from.
    path: &'static str,
    /// Its size in bytes, decoded.
    size: usize,
    /// The file, brotli compressed.
    brotli: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/figure_libraries.rs"));

static DECODED: [OnceLock<String>; EMBEDDED.len()] = [const { OnceLock::new() }; EMBEDDED.len()];

/// The names [`text`] knows, in load order: [`VEGA`], [`VEGA_LITE`], [`VEGA_INTERPRETER`].
pub fn names() -> impl Iterator<Item = &'static str> {
    EMBEDDED.iter().map(|library| library.name)
}

/// The source of the embedded library `name`, decoded on first use and kept for the life of
/// the process.
///
/// # Panics
///
/// When `name` is not one of [`names`]: the names are constants of this module, so an unknown
/// one is a mistake in the caller's code, not in its input.
pub fn text(name: &str) -> Cow<'static, str> {
    let index = EMBEDDED
        .iter()
        .position(|library| library.name == name)
        .unwrap_or_else(|| {
            panic!(
                "no embedded figure library is named {name:?}; the names are {:?}",
                names().collect::<Vec<_>>()
            )
        });
    Cow::Borrowed(
        DECODED[index]
            .get_or_init(|| decode(&EMBEDDED[index]))
            .as_str(),
    )
}

fn decode(library: &Embedded) -> String {
    let mut out = vec![0u8; library.size];
    let info = brotli_decompressor::brotli_decode(library.brotli, &mut out);
    assert!(
        matches!(
            info.result,
            brotli_decompressor::BrotliResult::ResultSuccess
        ) && info.decoded_size == library.size,
        "the embedded figure library {} ({}) did not decode to its {} bytes",
        library.name,
        library.path,
        library.size
    );
    String::from_utf8(out).unwrap_or_else(|_| {
        panic!(
            "the embedded figure library {} ({}) is not UTF-8",
            library.name, library.path
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use sha2::{Digest, Sha256};

    const PIN: &str = include_str!("figure/lib/pin.json");

    /// The total of every embedded library, brotli compressed, in bytes. Equal, not at most: an
    /// embedded file or the embedded list changes the shipped binaries, so it moves this number
    /// on purpose, together with the release ceilings in scripts/smoke-test-release-artifacts.sh.
    const EMBEDDED_BROTLI_BYTES: usize = 338_648;

    /// Every file pin.json records, by path: (size, sha256).
    fn pinned_files() -> std::collections::HashMap<String, (u64, String)> {
        let pin: Value = serde_json::from_str(PIN).expect("pin.json parses");
        let packages = pin["packages"].as_array().expect("pin.json lists packages");
        let derived = pin["derived"]
            .as_array()
            .expect("pin.json lists derived files");
        packages
            .iter()
            .flat_map(|package| {
                package["files"]
                    .as_array()
                    .expect("each package lists files")
                    .iter()
            })
            .chain(derived.iter())
            .map(|file| {
                (
                    file["path"].as_str().expect("path").to_string(),
                    (
                        file["size"].as_u64().expect("size"),
                        file["sha256"].as_str().expect("sha256").to_string(),
                    ),
                )
            })
            .collect()
    }

    #[test]
    fn each_embedded_library_decodes_to_its_pin() {
        let pinned = pinned_files();
        for library in EMBEDDED {
            let (size, sha256) = pinned.get(library.path).unwrap_or_else(|| {
                panic!(
                    "{} is embedded but pin.json does not record it",
                    library.path
                )
            });
            let decoded = text(library.name);
            assert_eq!(
                decoded.len() as u64,
                *size,
                "{} decoded to another size than its pin",
                library.path
            );
            assert_eq!(
                format!("{:x}", Sha256::digest(decoded.as_bytes())),
                *sha256,
                "{} decoded to other bytes than its pin; a stale build or an edited file",
                library.path
            );
        }
    }

    #[test]
    fn the_figure_worker_libraries_are_embedded_in_load_order() {
        assert_eq!(
            names().collect::<Vec<_>>(),
            [VEGA, VEGA_LITE, VEGA_INTERPRETER]
        );
    }

    #[test]
    fn embedded_libraries_fit_their_ceiling() {
        let total: usize = EMBEDDED.iter().map(|library| library.brotli.len()).sum();
        assert_eq!(
            total, EMBEDDED_BROTLI_BYTES,
            "the embedded figure libraries are {total} bytes compressed, not the measured {EMBEDDED_BROTLI_BYTES}; \
             if an embedded file or the list in build.rs changed on purpose, measure the release binaries, \
             raise their ceilings in scripts/smoke-test-release-artifacts.sh and set this number in the same change"
        );
    }

    #[test]
    fn a_library_is_decoded_once_per_process() {
        let first = text(VEGA_INTERPRETER);
        let second = text(VEGA_INTERPRETER);
        assert!(std::ptr::eq(first.as_ptr(), second.as_ptr()));
        assert!(first.contains("vegaInterpreter"));
    }

    #[test]
    #[should_panic(expected = "no embedded figure library is named \"plotly\"")]
    fn an_unknown_name_is_refused_with_the_known_names() {
        let _ = text("plotly");
    }
}
