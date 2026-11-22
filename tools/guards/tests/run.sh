#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

mkdir -p "$tmp/deps/crates/term-core/src" "$tmp/deps/crates/term-widgets/src"
cat > "$tmp/deps/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/*"]
resolver = "3"
EOF
for crate in term-core term-widgets; do
    cat > "$tmp/deps/crates/$crate/Cargo.toml" <<EOF
[package]
name = "$crate"
version = "0.1.0"
edition = "2024"
[dependencies]
EOF
    : > "$tmp/deps/crates/$crate/src/lib.rs"
done
cat >> "$tmp/deps/crates/term-core/Cargo.toml" <<'EOF'
term-widgets = { path = "../term-widgets" }
EOF
if DEPS_CHECK_ROOT="$tmp/deps" "$root/tools/deps-check" > "$tmp/deps.out" 2>&1; then
    echo "deps-check aceptó una dependencia prohibida"
    exit 1
fi

mkdir -p "$tmp/colors/crates/term-render/src"
printf 'pub const COLOR: &str = "#123456";\n' > "$tmp/colors/crates/term-render/src/lib.rs"
if GUARD_ROOT="$tmp/colors" python3 "$root/tools/guards/colors.py" > "$tmp/colors.out" 2>&1; then
    echo "colors aceptó un color literal"
    exit 1
fi

mkdir -p "$tmp/platform/crates/term-render/src"
printf 'use std::os::unix::io::RawFd;\n' > "$tmp/platform/crates/term-render/src/lib.rs"
if GUARD_ROOT="$tmp/platform" python3 "$root/tools/guards/platform.py" > "$tmp/platform.out" 2>&1; then
    echo "platform aceptó código de SO fuera de los crates permitidos"
    exit 1
fi

echo "guardas: casos negativos ok"
