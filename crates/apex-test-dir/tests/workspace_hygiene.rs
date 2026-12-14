//! The core's half of the scratch-directory rule: no test of this workspace spells a temporary
//! directory by hand (the shapes and their reasons: `apex_test_dir::audit`).

use apex_test_dir::audit::{offenders, Allowance, REMEDY};
use std::path::Path;

#[test]
fn no_test_spells_its_scratch_directory_by_hand() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("workspace root");
    const ALLOWED: [Allowance; 1] = [
        Allowance {
            path: "crates/apex-examples/examples/hot_reload.rs",
            uses: 1,
            why: "the example's config file, one fixed name overwritten per run",
        },
    ];
    let found = offenders(&root, &ALLOWED);
    assert!(found.is_empty(), "{REMEDY}\n  {}", found.join("\n  "));
}
