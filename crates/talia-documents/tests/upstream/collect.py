"""Packs recorded cases into one archive per format: `<case>.<ext>` with
`<case>.txt` (the text) or `<case>.failed`."""

import sys
import zipfile
from pathlib import Path

record, out = Path(sys.argv[1]), Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)
cases = {}
for path in sorted(record.iterdir()):
    if path.suffix not in (".txt", ".failed"):
        cases.setdefault(path.suffix[1:], []).append(path)
for extension, files in cases.items():
    with zipfile.ZipFile(out / f"{extension}.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for path in files:
            for entry in (path, path.with_suffix(".txt"), path.with_suffix(".failed")):
                if entry.exists():
                    info = zipfile.ZipInfo(entry.name, (1980, 1, 1, 0, 0, 0))
                    info.compress_type = zipfile.ZIP_DEFLATED
                    archive.writestr(info, entry.read_bytes())
    print(extension, len(files), "cases", (out / f"{extension}.zip").stat().st_size, "bytes")
