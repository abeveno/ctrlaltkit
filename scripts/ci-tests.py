# Rút phần báo lỗi trong kết quả của `cargo test`, để vừa trong các chú thích của GitHub.
#   python3 scripts/ci-tests.py <file kết quả>
import re
import sys

keep, blank, lines = False, 0, []
for line in open(sys.argv[1], encoding="utf-8", errors="replace"):
    line = re.sub(r"\x1b\[[0-9;]*m", "", line.rstrip())
    if line.startswith("---- ") or line.startswith("error"):
        keep, blank = True, 0
    elif line.startswith("failures:") or re.match(r"(test |running |test result|\s+(Running|Doc-tests|Compiling|Finished))", line):
        keep = False
    if keep and line and not line.startswith(("note: run with", "stack backtrace")):
        lines.append(line[:700])
    # Chương trình test chết giữa chừng thì không có phần "failures".
    elif "panicked at" in line or "signal:" in line or line.endswith("FAILED"):
        lines.append(line[:700])
print("\n".join(lines))
