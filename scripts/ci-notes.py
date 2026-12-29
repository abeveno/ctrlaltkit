# In một file thành các chú thích của GitHub Actions, để đọc kết quả mà không cần mở nhật ký.
#   python3 scripts/ci-notes.py <error|notice> <file>
# Mỗi chú thích chỉ giữ 4096 byte và mỗi bước chỉ có 10 chú thích mỗi loại, nên giữ phần cuối của file.
import sys

data = open(sys.argv[2], encoding="utf-8", errors="replace").read()
parts, part, size = [], "", 0
for line in data.splitlines(keepends=True):
    line = line[:1000]
    length = len(line.encode())
    if size + length > 3900 and part:
        parts.append(part)
        part, size = "", 0
    part, size = part + line, size + length
parts.append(part)
for part in parts[-9:]:
    print(f"::{sys.argv[1]}::" + part.replace("%", "%25").replace("\r", "").replace("\n", "%0A"))
