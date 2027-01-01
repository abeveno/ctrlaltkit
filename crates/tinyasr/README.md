# tinyasr (bản chép / copy)

Source: <https://github.com/dkaraush/tinyasr>, commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (v0.1.0), Apache-2.0 — see [LICENSE](LICENSE).

Changes made for Ctrl-Alt-Kit:

- the AVX-512 and AVX-VNNI code in `src/kernels.rs` is removed, because it needs Rust 1.89 or later; these processors use the AVX2 code, with the same results;
- Japanese gets the writing rules of Chinese in `src/model.rs` (`file_langs`), because its model file names none;
- a recording is checked for speech that got no words, and that part is decoded again on its own (`src/file.rs`, `with_missed`);
- the C headers, web demo, benchmarks and models are left out.

The models are not here: the app downloads them on demand from <https://huggingface.co/TelegramMessenger/TinyASR>.
