import hashlib
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import markdown  # noqa: E402

with open("corpus.md", encoding="utf-8") as f:
    text = f.read()

runs = int(sys.argv[1]) if len(sys.argv) > 1 else 30
html = ""
for _ in range(runs):
    html = markdown.markdown(text)

print(len(html), hashlib.sha256(html.encode()).hexdigest()[:16])
