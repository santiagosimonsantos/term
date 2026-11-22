#!/usr/bin/env python3
import os
import re
import sys
from pathlib import Path

root = Path(os.environ.get("GUARD_ROOT", "."))
allowed = {("crates", name) for name in ("term-pty", "term-ipc", "term-platform")}
patterns = re.compile(r"std\s*::\s*os\s*::\s*(?:unix|windows)|\b(?:libc|nix)\b")
cfg_start = re.compile(r"#\s*\[\s*cfg\s*!?\s*\(|\bcfg!\s*\(")
violations = []

def platform_cfg_lines(text):
    result = []
    for match in cfg_start.finditer(text):
        depth = 1
        quote = None
        escaped = False
        end = match.end()
        while end < len(text) and depth:
            char = text[end]
            if quote:
                if escaped:
                    escaped = False
                elif char == "\\":
                    escaped = True
                elif char == quote:
                    quote = None
            elif char in "\"'":
                quote = char
            elif char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
            end += 1
        expression = re.sub(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'', "", text[match.end():end])
        if re.search(r"\b(?:unix|windows|target_os)\b", expression):
            result.append(text.count("\n", 0, match.start()) + 1)
    return result

def in_allowed_crate(relative):
    return len(relative.parts) > 2 and relative.parts[:2] in allowed

for base in (root / "crates", root / "modules"):
    if not base.exists():
        continue
    for path in base.rglob("*.rs"):
        relative = path.relative_to(root)
        if in_allowed_crate(relative):
            continue
        source = path.read_text(errors="replace")
        for number, line in enumerate(source.splitlines(), 1):
            if patterns.search(line):
                violations.append((relative, number, "código de SO fuera de crates/term-pty, term-ipc y term-platform"))
        for number in platform_cfg_lines(source):
            violations.append((relative, number, "código de SO fuera de crates/term-pty, term-ipc y term-platform"))

for base in (root / "crates", root / "modules"):
    if not base.exists():
        continue
    for path in base.rglob("Cargo.toml"):
        relative = path.relative_to(root)
        if in_allowed_crate(relative):
            continue
        section = ""
        for number, line in enumerate(path.read_text(errors="replace").splitlines(), 1):
            header = re.match(r"\s*\[([^]]+)\]\s*$", line)
            if header:
                section = header.group(1)
                dependency_table = re.search(r"(?:^|\.)(?:dependencies|dev-dependencies|build-dependencies)\.(libc|nix)$", section)
                if dependency_table:
                    dep = dependency_table.group(1)
                    violations.append((relative, number, f"{dep} fuera de crates/term-pty, term-ipc y term-platform"))
                continue
            if "dependencies" not in section:
                continue
            if re.match(r"\s*(?:libc|nix)(?:\.workspace)?\s*=", line):
                dep = line.split("=", 1)[0].strip()
                violations.append((relative, number, f"{dep} fuera de crates/term-pty, term-ipc y term-platform"))

for path, number, rule in violations:
    print(f"{path}:{number}: {rule}")
sys.exit(bool(violations))
