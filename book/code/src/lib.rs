//! The code of the ApexForge_ECS book (ADR-026).
//!
//! A chapter never carries hand-written Rust: it includes a region of a test in `tests/`, marked
//! `// ANCHOR: name` ... `// ANCHOR_END: name`. `cargo test -p apex-book-code` compiles and runs
//! every one of them, and `tests/book_includes.rs` fails a chapter whose include points at a file
//! or a region that is not there, or that writes a Rust block by hand.
