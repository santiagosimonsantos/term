#!/usr/bin/env python3
import os
import re
import sys
from pathlib import Path

root = Path(os.environ.get("GUARD_ROOT", "."))
color = re.compile(r'''(?:r#*"|b?"|')#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})(?![0-9a-fA-F])(?:"#*|"|')|\bColor\s*\{[^}]*?\br\s*:''', re.DOTALL)
violations = []

def brace_change(line):
    quote = None
    escaped = False
    count = 0
    index = 0
    while index < len(line):
        char = line[index]
        if quote:
            if escaped:
                escaped = False
            elif char == "\\":
                escaped = True
            elif char == quote:
                quote = None
        elif char in "\"'":
            quote = char
        elif line[index:index + 2] == "//":
            break
        elif char == "{":
            count += 1
        elif char == "}":
            count -= 1
        index += 1
    return count

def masked_test_lines(lines):
    masked = list(lines)
    index = 0
    while index < len(lines):
        line = lines[index]
        marker = line.find("#[cfg(test)]")
        if marker < 0:
            index += 1
            continue
        start = index
        item = line[marker + len("#[cfg(test)]"):].strip()
        while not item and index + 1 < len(lines):
            index += 1
            item = lines[index].strip()
        masked[start:index + 1] = [""] * (index - start + 1)
        if not item:
            index += 1
            continue
        depth = 0
        has_body = False
        while index < len(lines):
            current = item if index == start else lines[index]
            change = brace_change(current)
            if "{" in current:
                has_body = True
            depth += change
            masked[index] = ""
            if has_body and depth <= 0:
                break
            if not has_body and ";" in current:
                break
            index += 1
        index += 1
    return masked

for base in (root / "crates", root / "modules"):
    if not base.exists():
        continue
    for path in base.rglob("*.rs"):
        relative = path.relative_to(root)
        if "tests" in relative.parts:
            continue
        if relative.parts[:2] in (("crates", "term-core"), ("crates", "term-config")):
            continue
        lines = path.read_text(errors="replace").splitlines()
        text = "\n".join(masked_test_lines(lines))
        for match in color.finditer(text):
            violations.append((relative, text.count("\n", 0, match.start()) + 1))

for path, number in violations:
    print(f"{path}:{number}: color literal fuera de term-core, term-config o tests")
sys.exit(bool(violations))
