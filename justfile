# List available recipes
help:
    @just --list

# Build the optimized executable
build:
    cargo build --release

# Build the viewer and the on-demand collections helper
gallery: build
    cargo build --release --manifest-path index/Cargo.toml --target-dir target

# Build the viewer with both optional helpers
vault: gallery
    cargo build --release --manifest-path vault/Cargo.toml --target-dir target

# Build and open an image
run image:
    cargo run --release -- "{{image}}"

# Open the print dialog at startup for debugging
debug-print image:
    BIV_DEBUG_PRINT=1 cargo run --release -- "{{image}}"

# Type-check all targets without producing an executable
check:
    cargo check --all-targets

# Run the test suite
test:
    cargo test
    cargo test --manifest-path index/Cargo.toml --workspace --target-dir target

# Exercise collections and the browser on a GTK display
test-browser:
    cargo build --manifest-path index/Cargo.toml --target-dir target
    BIV_TEST_INDEX_HELPER="$PWD/target/debug/biv-index" cargo test --test browser -- --ignored

# Check Rust formatting
fmt:
    cargo fmt --check
    cargo fmt --manifest-path index/Cargo.toml --all --check
    cargo fmt --manifest-path vault/Cargo.toml --check

# Remove Cargo build artifacts
clean:
    cargo clean
