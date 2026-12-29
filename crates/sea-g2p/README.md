# sea-g2p (bản rút gọn / trimmed copy)

Source: <https://github.com/pnnbao97/sea-g2p>, commit `5d805f484a5c4ec1c91b72a3ebcb65f76f64777b` (v0.13.1), Apache-2.0 — see [LICENSE](LICENSE).

Changes made for Ctrl-Alt-Kit:

- only Vietnamese and English are kept (no Thai, Indonesian, Python or C interface);
- the three large word lists are text files instead of Rust arrays, which took more than ten minutes to compile;
- batch functions (and the `rayon` dependency) are removed.

The phoneme dictionary (`sea_g2p.bin`) is not here: the app downloads it on demand.
