#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/../../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

expect_failure() {
    output=$1
    shift
    if "$@" > "$output" 2>&1; then
        echo "se esperaba una infracción: $output"
        exit 1
    fi
    if ! grep -Eq ':[0-9]+: ' "$output"; then
        echo "fallo sin diagnóstico fichero:línea: $output"
        cat "$output"
        exit 1
    fi
}

expect_success() {
    output=$1
    shift
    if ! "$@" > "$output" 2>&1; then
        echo "falló un caso permitido: $output"
        cat "$output"
        exit 1
    fi
}

color_root="$tmp/colors"
mkdir -p "$color_root/crates/term-render/src" "$color_root/crates/term-render/tests" "$color_root/crates/term-config/src"
printf '%s\n' '// see #123' 'let pane = "pane #100";' > "$color_root/crates/term-render/src/lib.rs"
expect_success "$tmp/color-comment.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"
printf '%s\n' 'pub const COLOR: &str = "#123456";' > "$color_root/crates/term-render/src/lib.rs"
expect_failure "$tmp/color-literal.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"
printf '%s\n' 'let c = Color { g: 1, r: 2 };' > "$color_root/crates/term-render/src/lib.rs"
expect_failure "$tmp/color-fields.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"
printf '%s\n' '#[cfg(test)] mod t { const C: &str = "#fff"; }' 'pub const C: &str = "#000";' > "$color_root/crates/term-render/src/lib.rs"
expect_failure "$tmp/color-inline-cfg.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"
printf '%s\n' '#[cfg(test)] mod tests;' 'pub const C: &str = "#000";' > "$color_root/crates/term-render/src/lib.rs"
expect_failure "$tmp/color-cfg-no-body.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"
printf '%s\n' '#[cfg(test)] mod tests { const C: &str = "#fff"; }' > "$color_root/crates/term-render/src/lib.rs"
printf '%s\n' 'pub const C: &str = "#fff";' > "$color_root/crates/term-render/tests/integration.rs"
printf '%s\n' 'pub const C: &str = "#fff";' > "$color_root/crates/term-config/src/lib.rs"
expect_success "$tmp/color-exceptions.out" env GUARD_ROOT="$color_root" python3 "$root/tools/guards/colors.py"

platform_root="$tmp/platform"
mkdir -p "$platform_root/crates/term-render/src" "$platform_root/crates/term-pty/src" "$platform_root/modules/term-pty/src"
for source in '#[cfg(not(windows))]' '#[cfg(all(unix, target_os = "linux"))]' '#[cfg(any(target_os = "linux"))]' 'let _ = cfg!(unix);' 'let _ = cfg!(target_os = "linux");' 'extern crate libc;' 'use libc;' 'use nix;'; do
    printf '%s\n' "$source" > "$platform_root/crates/term-render/src/lib.rs"
    expect_failure "$tmp/platform-rust.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"
done
printf '%s\n' '#[cfg(any(' '    target_os = "linux",' '    not(windows)' '))]' > "$platform_root/crates/term-render/src/lib.rs"
expect_failure "$tmp/platform-multiline.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"
printf '%s\n' 'use libc;' > "$platform_root/crates/term-pty/src/lib.rs"
printf '%s\n' 'use nix;' > "$platform_root/modules/term-pty/src/lib.rs"
expect_failure "$tmp/platform-path.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"
printf '%s\n' 'fn main() {}' > "$platform_root/crates/term-render/src/lib.rs"
printf '%s\n' 'fn main() {}' > "$platform_root/modules/term-pty/src/lib.rs"
printf '%s\n' '#[cfg(feature = "unix")]' 'let _ = cfg!(feature = "windows");' > "$platform_root/crates/term-render/src/lib.rs"
expect_success "$tmp/platform-feature.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"
mkdir -p "$platform_root/crates/term-render"
for manifest in '[dependencies.libc]' '[dependencies]' 'nix.workspace = true' '[target."cfg(unix)".dependencies]' 'libc = "0.2"'; do
    if [ "$manifest" = '[dependencies.libc]' ]; then
        printf '%s\n' "$manifest" 'version = "0.2"' > "$platform_root/crates/term-render/Cargo.toml"
    elif [ "$manifest" = '[dependencies]' ]; then
        printf '%s\n' "$manifest" 'nix.workspace = true' > "$platform_root/crates/term-render/Cargo.toml"
    elif [ "$manifest" = '[target."cfg(unix)".dependencies]' ]; then
        printf '%s\n' "$manifest" 'libc = "0.2"' > "$platform_root/crates/term-render/Cargo.toml"
    else
        printf '%s\n' '[dependencies]' "$manifest" > "$platform_root/crates/term-render/Cargo.toml"
    fi
    expect_failure "$tmp/platform-manifest.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"
done
printf '%s\n' '[dependencies]' 'libc = "0.2"' > "$platform_root/crates/term-pty/Cargo.toml"
rm "$platform_root/crates/term-render/Cargo.toml"
expect_success "$tmp/platform-exception.out" env GUARD_ROOT="$platform_root" python3 "$root/tools/guards/platform.py"

deps_root="$tmp/deps"
mkdir -p "$deps_root/crates"
cat > "$deps_root/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/*"]
resolver = "3"
EOF
for crate in term-core term-widgets term-pty term-vt mod-shell mod-other term-app consumer wgpu; do
    mkdir -p "$deps_root/crates/$crate/src"
    cat > "$deps_root/crates/$crate/Cargo.toml" <<EOF
[package]
name = "$crate"
version = "0.1.0"
edition = "2024"
[dependencies]
EOF
    : > "$deps_root/crates/$crate/src/lib.rs"
done
cat > "$deps_root/crates/mod-other/Cargo.toml" <<EOF
[package]
name = "mod-other"
version = "0.1.0"
edition = "2024"
[dependencies]
term-core = { path = "../term-core" }
term-widgets = { path = "../term-widgets" }
EOF
cat > "$deps_root/crates/mod-shell/Cargo.toml" <<EOF
[package]
name = "mod-shell"
version = "0.1.0"
edition = "2024"
EOF

deps_case() {
    package=$1
    dependency=$2
    output=$3
    case "$dependency" in
        mod-*) path=../mod-other ;;
        wgpu) path=../wgpu ;;
    esac
    cat > "$deps_root/crates/$package/Cargo.toml" <<EOF
[package]
name = "$package"
version = "0.1.0"
edition = "2024"
[dependencies]
$dependency = { path = "$path" }
EOF
    expect_failure "$output" env DEPS_CHECK_ROOT="$deps_root" "$root/tools/deps-check"
}

deps_case mod-shell mod-other "$tmp/deps-mod-to-mod.out"
cat > "$deps_root/crates/wgpu/Cargo.toml" <<'EOF'
[package]
name = "wgpu"
version = "0.1.0"
edition = "2024"
EOF
deps_case mod-shell wgpu "$tmp/deps-mod-to-wgpu.out"
deps_case consumer mod-other "$tmp/deps-app-only.out"
cat > "$deps_root/crates/term-app/Cargo.toml" <<'EOF'
[package]
name = "term-app"
version = "0.1.0"
edition = "2024"
[dependencies]
mod-other = { path = "../mod-other" }
EOF
cat > "$deps_root/crates/consumer/Cargo.toml" <<'EOF'
[package]
name = "consumer"
version = "0.1.0"
edition = "2024"
EOF
cat > "$deps_root/crates/mod-shell/Cargo.toml" <<'EOF'
[package]
name = "mod-shell"
version = "0.1.0"
edition = "2024"
[dependencies]
term-core = { path = "../term-core" }
term-widgets = { path = "../term-widgets" }
term-pty = { path = "../term-pty" }
term-vt = { path = "../term-vt" }
EOF
expect_success "$tmp/deps-app.out" env DEPS_CHECK_ROOT="$deps_root" "$root/tools/deps-check"
cat > "$deps_root/crates/term-app/Cargo.toml" <<'EOF'
[package]
name = "term-app"
version = "0.1.0"
edition = "2024"
EOF
cat > "$deps_root/crates/mod-shell/Cargo.toml" <<'EOF'
[package]
name = "mod-shell"
version = "0.1.0"
edition = "2024"
[dependencies]
term-pty = { path = "../term-pty" }
term-vt = { path = "../term-vt" }
EOF
expect_success "$tmp/deps-shell.out" env DEPS_CHECK_ROOT="$deps_root" "$root/tools/deps-check"
cat > "$deps_root/crates/consumer/Cargo.toml" <<'EOF'
[package]
name = "consumer"
version = "0.1.0"
edition = "2024"
[dev-dependencies]
mod-other = { path = "../mod-other" }
EOF
expect_success "$tmp/deps-dev.out" env DEPS_CHECK_ROOT="$deps_root" "$root/tools/deps-check"

echo "guardas: casos negativos y positivos ok"
