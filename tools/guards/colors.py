#!/usr/bin/env python3
import os
import re
import sys
from pathlib import Path

root = Path(os.environ.get("GUARD_ROOT", "."))
color = re.compile(r"#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})(?![0-9a-fA-F])|\bColor\s*\{\s*r\s*:")
violations = []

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
        test_depth = None
        masked = []
        for number, line in enumerate(lines, 1):
            if "#[cfg(test)]" in line:
                test_depth = 0
                masked.append("")
                continue
            if test_depth is not None:
                change = line.count("{") - line.count("}")
                if test_depth == 0:
                    if "{" in line:
                        test_depth = change
                        if test_depth <= 0:
                            test_depth = None
                else:
                    test_depth += change
                    if test_depth <= 0:
                        test_depth = None
                masked.append("")
                continue
            masked.append(line)
        text = "\n".join(masked)
        for match in color.finditer(text):
            violations.append((relative, text.count("\n", 0, match.start()) + 1))

for path, number in violations:
    print(f"{path}:{number}: color literal fuera de term-core, term-config o tests")
sys.exit(bool(violations))
