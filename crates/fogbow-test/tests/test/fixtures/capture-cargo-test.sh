#!/bin/sh
# Regenerate the parser fixtures with stable Cargo. Pass a Cargo command prefix
# (including any local build wrapper) as arguments when needed.
set -eu
export CARGO_INCREMENTAL=0 LC_ALL=C RUST_BACKTRACE=0 RUSTUP_AUTO_INSTALL=0
unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_BUILD_DIR CARGO_BUILD_TARGET
ulimit -c 0

fixtures=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$fixtures/../../../../.." && pwd)
scratch=$(mktemp -d)
scratch=$(cd "$scratch" && pwd -P)
trap 'rm -rf "$scratch"' EXIT
[ "$#" -gt 0 ] || set -- cargo +stable

capture() (
    name="$1" expected="$2" directory="$3" status=0
    shift 3
    (cd "$directory" && "$@" test --offline --workspace --no-fail-fast --jobs 1 \
        --color never -- --color never --test-threads=1) > "$scratch/raw" 2>&1 || status=$?
    if [ "$status" -ne "$expected" ]; then
        cat "$scratch/raw" >&2
        exit 1
    fi
    # Keep the output layout, but remove the wrapper banner and volatile values.
    sed -E "/^\\[cargo-turn\\]/d
        s@$scratch/@<capture>/@g
        s/[0-9]+\\.[0-9]+s(;|\$)/0.00s\\1/g
        s/\\([0-9]+\\)( panicked at )/(0)\\1/" "$scratch/raw" > "$fixtures/cargo-test-$name.txt"
)

mkdir -p "$scratch/sample"
cp -R "$repo/fixtures/rust-sample/src" "$repo/fixtures/rust-sample/tests" \
    "$repo/fixtures/rust-sample/examples" "$repo/fixtures/rust-sample"/Cargo.* "$scratch/sample"
capture pass 0 "$scratch/sample" "$@"

# Exercise the older executable layout and the header without the "unittests" label.
sed -E 's@^([[:space:]]+Running )(unittests )?(.+) \(.*/([^/]+)\)$@\1\3 (target/debug/deps/\4)@' \
    "$fixtures/cargo-test-pass.txt" > "$fixtures/cargo-test-deps.txt"

workspace="$scratch/workspace"
mkdir -p "$workspace/crates/alpha/src" "$workspace/crates/alpha/tests" \
    "$workspace/crates/beta/src" "$workspace/crates/beta/tests"
cat > "$workspace/Cargo.toml" <<'TOML'
[workspace]
members = ["crates/alpha", "crates/beta"]
resolver = "3"
TOML
for package in alpha beta; do
    cat > "$workspace/crates/$package/Cargo.toml" <<TOML
[package]
name = "$package"
version = "0.1.0"
edition = "2024"
TOML
done
cat >> "$workspace/crates/alpha/Cargo.toml" <<'TOML'

[[test]]
name = "unharnessed"
path = "tests/unharnessed.rs"
harness = false
TOML
cat > "$workspace/crates/alpha/src/lib.rs" <<'RS'
/// ```compile_fail
/// let _: u8 = "wrong type";
/// ```
///
/// ```no_run
/// panic!("must not run");
/// ```
pub struct Wrapper<T>(pub T);

#[cfg(test)]
mod tests {
    #[test]
    fn captured_stdout() {
        println!("captured output");
        println!("test spoofed ... ok");
        println!("test result: FAILED. 2 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.00s");
        panic!("first line\nsecond line");
    }

    #[test]
    #[ignore]
    fn skipped() {}

    #[test]
    #[ignore = "needs a display"]
    fn skipped_with_reason() {}

    #[test]
    #[should_panic]
    fn expected_panic() {
        panic!("expected");
    }

    #[test]
    fn r#type() {}
}
RS
cat > "$workspace/crates/alpha/tests/it.rs" <<'RS'
#[test]
fn ordinary_pass() {}
RS
cat > "$workspace/crates/alpha/tests/unharnessed.rs" <<'RS'
fn main() {
    println!("custom harness");
}
RS
cat > "$workspace/crates/beta/src/lib.rs" <<'RS'
#[test]
fn before_abort() {}

#[test]
fn crash() {
    std::process::abort();
}
RS
cat > "$workspace/crates/beta/tests/it.rs" <<'RS'
#[test]
fn ordinary_pass() {}
RS
capture workspace 101 "$workspace" "$@"

mkdir -p "$scratch/broken/src"
cat > "$scratch/broken/Cargo.toml" <<'TOML'
[package]
name = "broken"
version = "0.1.0"
edition = "2024"

[workspace]
TOML
cat > "$scratch/broken/src/lib.rs" <<'RS'
pub const VALUE: u8 = "wrong type";
RS
capture compile-error 101 "$scratch/broken" "$@"
