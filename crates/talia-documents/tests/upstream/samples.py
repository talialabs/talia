"""Sample documents of our own, besides those upstream's tests build. All the
text in them is made up."""

import sys
import zipfile
from pathlib import Path

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"


def package(path, parts, method=zipfile.ZIP_DEFLATED, encoding="utf-8"):
    with zipfile.ZipFile(path, "w") as archive:
        for name, content in parts.items():
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.compress_type = method
            data = content if isinstance(content, bytes) else content.encode(encoding)
            archive.writestr(info, data)


def word(body):
    return f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>\n'


def p(text, style=None):
    properties = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
    return f'<w:p>{properties}<w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


def samples(folder):
    table = "<w:tbl>" + "".join(
        "<w:tr>" + "".join(f"<w:tc>{p(cell)}</w:tc>" for cell in row) + "</w:tr>"
        for row in (("Item", "Count"), ("Bolts", "12"), ("", "3"))
    ) + "</w:tbl>"
    report = word(p("Report", "Heading1") + p("First line &amp; &#x2014; more.") + table + p("After  the table."))
    package(folder / "report.docx", {"word/document.xml": report})
    package(folder / "stored.docx", {"word/document.xml": report}, zipfile.ZIP_STORED)
    package(folder / "utf16.docx", {"word/document.xml": report.replace("UTF-8", "UTF-16")}, encoding="utf-16")
    package(folder / "cr.docx", {"word/document.xml": word(p("one\r\ntwo\rthree")).replace("><", ">\r\n<")})
    package(folder / "doctype.docx", {"word/document.xml": '<!DOCTYPE x [<!ENTITY a "boom">]><w:document><w:body><w:p><w:r><w:t>&a;</w:t></w:r></w:p></w:body></w:document>'})
    package(folder / "doctype-unused.docx", {"word/document.xml": '<!DOCTYPE x SYSTEM "http://example.invalid/x.dtd"><w:document><w:body><w:p><w:r><w:t>kept</w:t></w:r></w:p></w:body></w:document>'})
    broken = {
        "unclosed": "<w:document><w:body>",
        "mismatch": "<w:document><w:body></w:document></w:body>",
        "twice": '<w:document a="1" a="2"/>',
        "two-roots": "<a/><b/>",
        "bare-amp": "<a>x & y</a>",
        "cdata-end": "<a>]]></a>",
        "control": "<a>\x01</a>",
        "late-declaration": '<a/><?xml version="1.0"?>',
        "dashes": "<a><!-- x -- y --></a>",
    }
    for name, source in broken.items():
        package(folder / f"broken-{name}.docx", {"word/document.xml": source})
    package(folder / "deep.docx", {"word/document.xml": word("<w:p>" * 140 + "</w:p>" * 140)})
    package(folder / "deep-after-text.docx", {"word/document.xml": word(p("seen") + "<w:x>" * 140 + "</w:x>" * 140)})
    package(folder / "nodes.docx", {"word/document.xml": word(p("kept") + "<w:p><w:r><w:t>x</w:t></w:r></w:p>" * 70000)})
    package(folder / "ratio.docx", {"word/document.xml": word(p("a" * 400_000))})
    package(folder / "empty.docx", {"word/document.xml": word("")})
    package(folder / "no-main.docx", {"other.xml": "<a/>"})
    package(folder / "entries.docx", {"word/document.xml": report, **{f"x/{n}.bin": "" for n in range(2100)}}, zipfile.ZIP_STORED)
    package(folder / "traversal.docx", {"../word/document.xml": report})
    package(folder / "backslash.docx", {"word\\document.xml": report})
    (folder / "not-a-zip.docx").write_text("just text")


if __name__ == "__main__":
    samples(Path(sys.argv[1]))
