"""Makes `harbour.epub`, the invented book of the scenes and tests: python3 harbour_book.py"""

import pathlib
import struct
import zipfile
import zlib


def page(title, body):
    return f"""<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>{title}</title><link rel="stylesheet" type="text/css" href="../styles/book.css"/></head>
<body>{body}</body></html>
"""


def picture(width=320, height=120):
    """A lamp over water."""
    rows = b""
    for y in range(height):
        rows += b"\0"
        for x in range(width):
            near = (x - 160) ** 2 + (y - 40) ** 2
            if near < 400:
                rows += bytes((255, 214, 92))
            elif y > 80:
                rows += bytes((34, 88 + (x // 8 + y) % 9 * 6, 128))
            else:
                rows += bytes((24, 40, 72 + max(0, 90 - near // 90)))
    chunk = lambda kind, data: (
        struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    )
    head = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", head)
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


WATCH = "The lamp was lit at dusk and burned until the harbour was bright again. "
FILES = {
    "META-INF/container.xml": """<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>
""",
    "OEBPS/book.opf": """<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">harbour</dc:identifier>
<dc:title>The Harbour Lamp</dc:title><dc:language>en</dc:language></metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="css" href="styles/book.css" media-type="text/css"/>
<item id="lamp" href="pictures/lamp.png" media-type="image/png"/>
<item id="one" href="text/one.xhtml" media-type="application/xhtml+xml"/>
<item id="two" href="text/two.xhtml" media-type="application/xhtml+xml"/>
<item id="notes" href="text/notes.xhtml" media-type="application/xhtml+xml"/>
</manifest>
<spine><itemref idref="one"/><itemref idref="two"/><itemref idref="notes"/></spine>
</package>
""",
    "OEBPS/nav.xhtml": page(
        "Contents",
        """<nav epub:type="toc"><ol><li><a href="text/one.xhtml">The Lamp</a></li>
<li><a href="text/two.xhtml">The Tide</a><ol><li><a href="text/two.xhtml#ebb">Ebb</a></li></ol></li>
</ol></nav>""",
    ),
    "OEBPS/styles/book.css": "h1 { text-align: center } .lead { font-style: italic }\n"
    "img { display: block; margin: 16px auto }\n",
    "OEBPS/pictures/lamp.png": picture(),
    "OEBPS/text/one.xhtml": page(
        "The Lamp",
        """<h1>The Lamp</h1><p class="lead">What the keeper wrote down in the first winter.</p>
<p><img src="../pictures/lamp.png" alt="A lamp over the water"/></p>
<p>Every evening the keeper climbed the <b>ninety steps</b>, trimmed the wick and wrote the hour in the book.
The water is described in <a href="two.xhtml#ebb">the next chapter</a>, and the counting in
<a href="notes.xhtml">a note</a>.</p><a id="end"/><blockquote><p>No ship was lost while it burned.</p></blockquote>
<ul><li>wicks, two dozen</li><li>oil, three barrels</li></ul><script>document.body.remove()</script>""",
    ),
    "OEBPS/text/two.xhtml": page(
        "The Tide",
        "<h1>The Tide</h1>"
        + f"<p>{WATCH * 6}</p>" * 12
        + '<h2 id="ebb">Ebb</h2>'
        + f"<p>{WATCH * 6}</p>" * 12,
    ),
    "OEBPS/text/notes.xhtml": page(
        "A Note", '<h1>A Note</h1><p>Counted twice. <a href="one.xhtml#end">Back</a></p>'
    ),
}

with zipfile.ZipFile(pathlib.Path(__file__).with_name("harbour.epub"), "w") as book:
    when = (2026, 3, 4, 0, 0, 0)
    mime = zipfile.ZipInfo("mimetype", when)
    book.writestr(mime, "application/epub+zip")
    for name, content in FILES.items():
        info = zipfile.ZipInfo(name, when)
        info.compress_type = zipfile.ZIP_DEFLATED
        book.writestr(info, content)
