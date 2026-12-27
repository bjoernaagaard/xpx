# xpx

Fast, standalone Python analyzer written in Rust on Astral's `ruff_python_parser`, `ruff_python_ast`, and `ruff_python_semantic` crates.

## Usage

```bash
xpx check path/to/project
xpx check --fix path/to/project
xpx rules
```

## Development

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo bench --bench analyzer -- --quick
uv build --wheel
```
