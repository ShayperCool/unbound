//! Makes the identities of the cache producers (`PRODUCERS` in `src/producers.rs`) from the
//! workspace's files and builds them into the crate.
#[path = "src/scan.rs"]
mod scan;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

// The producers, as `src/lib.rs` lists them (the build script cannot use the crate itself).
include!("src/producers.rs");

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut rerun: BTreeSet<PathBuf> = BTreeSet::from([root.join("Cargo.lock")]);
    for producer in &PRODUCERS {
        let (files, watched) =
            scan::producing_sources_for(&root, producer.crates, producer.extra_paths)
                .expect("reading the producing sources");
        rerun.extend(watched);
        rerun.extend(files.iter().cloned());
        let id = scan::identity(&root, &files).expect("hashing the producing sources");
        println!("cargo:rustc-env={}={id}", producer.env);
    }
    for path in rerun {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}
