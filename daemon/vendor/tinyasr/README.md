# tinyasr, vendored

`src/` is https://github.com/dkaraush/tinyasr at c2e03f26442ab2e4b9e14c3919a85eede2f86d84 (Apache-2.0), without its C API
(`ffi.rs`, `lid/ffi.rs`), which only the `c-api` feature compiles. The sources are not changed.

It is here because the crate on crates.io (0.1.0) is older, without the context biasing we use, and because the
repository holds 1.7 GB of models in its history, which every build would fetch as a git dependency. The models are
downloaded by the daemon when they are needed (`daemon/src/local_speech.rs`); their pinned commit must match this one.
