#!/usr/bin/env python3
import os
import re
import sys
from pathlib import Path

root = Path(os.environ.get("GUARD_ROOT", "."))
allowed = {"term-pty", "term-ipc", "term-platform"}
patterns = re.compile(r"std::os::(?:unix|windows)|\b(?:libc|nix)::|#\s*\[\s*cfg\s*\(\s*(?:unix|windows|target_os)")
violations = []

for base in (root / "crates", root / "modules"):
    if not base.exists():
        continue
    for path in base.rglob("*.rs"):
        relative = path.relative_to(root)
        crate = relative.parts[1] if len(relative.parts) > 1 else ""
        if crate in allowed:
            continue
        for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
            if patterns.search(line):
                violations.append((relative, number, "código de SO fuera de crates/term-pty, term-ipc y term-platform"))

for base in (root / "crates", root / "modules"):
    if not base.exists():
        continue
    for path in base.rglob("Cargo.toml"):
        crate = path.parent.name
        if crate in allowed:
            continue
        section = ""
        for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
            if line.strip().startswith("["):
                section = line.strip()
            if re.match(r"\s*(?:libc|nix)\s*=", line) and "dependencies" in section:
                violations.append((path.relative_to(root), number, "libc/nix fuera de crates/term-pty, term-ipc y term-platform"))

for path, number, rule in violations:
    print(f"{path}:{number}: {rule}")
sys.exit(bool(violations))
