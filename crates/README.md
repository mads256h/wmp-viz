# Rust port

| crate | what |
|---|---|
| `wmpvis-core` | the visualizations: deterministic, no platform dependencies |
| `wmpvis-web` | WebAssembly build of the core with a plain C ABI; used by `web/` |
| `wmpvis-refdiff` | replays a `harness/run.sh` capture through the port and diffs the frames |

Everything below runs inside `nix develop`.

```sh
cargo test                                   # unit tests + reference tests (those skip without captures)
web/build.sh && python3 -m http.server -d web 8000    # then open http://localhost:8000

# Reference checks against the original DLL (needs wmp/mpvis.dll):
harness/run.sh captures/rand-trace --frames 9000 --trace-rand   # input for the scheduler trace test
harness/run.sh captures/alchemy --frames 300
cargo run --release -p wmpvis-refdiff -- captures/alchemy --out captures/alchemy-port
```

Porting rules (see `PLAN.md`): output must match the original pixel for pixel. Keep
the original's operation order and integer/float types, model `double` as `f64`
and `float` constants as `f32 as f64`, and route every `rand()` through
`wmpvis_core::Rand`. Enhancements must be opt-in and never change default output
(`docs/re/enhancements.md`).
