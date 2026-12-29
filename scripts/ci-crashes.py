# In chỗ chết của các chương trình vừa bị macOS dừng, lấy từ báo cáo của hệ thống.
import glob
import json
import os
import time

time.sleep(20)  # macOS ghi báo cáo sau vài giây.
for path in sorted(glob.glob(os.path.expanduser("~/Library/Logs/DiagnosticReports/*.ips")), key=os.path.getmtime)[-3:]:
    try:
        report = json.loads(open(path, encoding="utf-8", errors="replace").read().split("\n", 1)[1])
        print("==", os.path.basename(path), json.dumps(report.get("exception")), json.dumps(report.get("termination")), json.dumps(report.get("asi")))
        for frame in report["threads"][report.get("faultingThread", 0)]["frames"][:30]:
            print("  ", report["usedImages"][frame["imageIndex"]].get("name"), frame.get("symbol"), frame.get("sourceFile"), frame.get("sourceLine"))
    except (KeyError, IndexError, ValueError) as error:
        print("==", path, repr(error))
