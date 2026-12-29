"""Đọc `cargo --message-format=json` từ đầu vào chuẩn, in lại lỗi dưới dạng chú thích của GitHub.

GitHub chỉ giữ 10 chú thích mỗi bước, nên nhiều lỗi được gom vào một chú thích.
"""

import json
import sys

errors = []
for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        print(line, end="")
        continue
    if message.get("reason") != "compiler-message":
        continue
    message = message["message"]
    if message["level"] not in ("error", "warning") or not message["spans"]:
        continue
    text = message["rendered"]
    print(text)
    if text not in errors:
        errors.append(text)

errors.sort(key=lambda text: not text.startswith("error"))
groups = [""]
for text in errors:
    if len(groups[-1]) + len(text) > 30000:
        groups.append("")
    groups[-1] += text + "\n"
for group in groups[:9]:
    if group:
        escaped = group.replace("%", "%25").replace("\r", "").replace("\n", "%0A")
        print(f"::{'error' if group.startswith('error') else 'warning'}::{escaped}")
