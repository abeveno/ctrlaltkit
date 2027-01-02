# pageant 0.2.2

Copy of the [pageant](https://crates.io/crates/pageant) crate by Eugene (Apache-2.0, part of
[russh](https://github.com/warp-tech/russh)). The only change is in `src/interface.rs`: one `let` chain was written
out so that Rust 1.87 can build it. Remove this folder and the `[patch.crates-io]` entry when the project moves to
Rust 1.88 or later.
