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

    workbooks(folder)
    presentations(folder)


S = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
MC = "http://schemas.openxmlformats.org/markup-compatibility/2006"
PR = "http://schemas.openxmlformats.org/package/2006/relationships"


def relationships(*items):
    found = "".join(
        f'<Relationship Id="{ident}" Type="{R}/{kind}" Target="{target}"{extra}/>'
        for ident, kind, target, extra in items
    )
    return f'<Relationships xmlns="{PR}">{found}</Relationships>'


def cell(ref, value, kind=None, style=None, formula=None):
    attributes = f' r="{ref}"' if ref else ""
    attributes += f' t="{kind}"' if kind else ""
    attributes += f' s="{style}"' if style is not None else ""
    content = f"<f>{formula}</f>" if formula else ""
    if value is not None:
        content += f"<is><t>{value}</t></is>" if kind == "inlineStr" else f"<v>{value}</v>"
    return f"<c{attributes}>{content}</c>"


def sheet(rows, before=""):
    return f'<worksheet xmlns="{S}" xmlns:mc="{MC}">{before}<sheetData>{rows}</sheetData></worksheet>'


def workbook(sheets, parts, strings=(), styles=None, properties=""):
    listed = "".join(
        f'<sheet{f" name={chr(34)}{name}{chr(34)}" if name is not None else ""} sheetId="{n}" r:id="rId{n}"/>'
        for n, name in enumerate(sheets, 1)
    )
    found = {
        "xl/workbook.xml": f'<workbook xmlns="{S}" xmlns:r="{R}">{properties}<sheets>{listed}</sheets></workbook>',
        "xl/_rels/workbook.xml.rels": relationships(
            *((f"rId{n}", "worksheet", f"worksheets/sheet{n}.xml", "") for n in range(1, len(parts) + 1)),
            ("rId90", "styles", "styles.xml", ""),
            ("rId91", "sharedStrings", "/xl/sharedStrings.xml", ""),
        ),
    }
    for n, part in enumerate(parts, 1):
        found[f"xl/worksheets/sheet{n}.xml"] = part
    if strings:
        found["xl/sharedStrings.xml"] = f'<sst xmlns="{S}">{"".join(f"<si>{item}</si>" for item in strings)}</sst>'
    if styles:
        found["xl/styles.xml"] = f'<styleSheet xmlns="{S}">{styles}</styleSheet>'
    return found


def workbooks(folder):
    strings = (
        "<t>Name</t>",
        "<r><t>ri</t></r><r><t>ch </t></r><rPh><t>no</t></rPh>",
        '<r><t>x</t></r><r><rPr><vertAlign val="superscript"/></rPr><t>2</t></r><r><rPr><vertAlign val="subscript"/></rPr><t> -3 </t></r>',
        '<r><rPr><rFont val=" Symbol "/></rPr><t>&#xF061;&#xF062;</t></r><r><rPr><vertAlign val="superscript"/></rPr><t>th</t></r>',
        "<t>a_x000D_b _x005F_x0041_ _x0041_ _xD83D__xDE00_ _x0009_</t>",
        "<t>   </t>",
        "<t>two\nlines\tand tab</t>",
    )
    styles = (
        '<numFmts><numFmt numFmtId="164" formatCode="0.00&#10;x"/><numFmt numFmtId="165" formatCode="GENERAL"/>'
        '<numFmt numFmtId=" 0166 " formatCode="yyyy-mm-dd"/><numFmt numFmtId="167"/></numFmts>'
        '<dxfs><dxf><numFmt numFmtId="14" formatCode="not this"/></dxf></dxfs>'
        '<cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="165"/>'
        '<xf numFmtId="166"/><xf numFmtId="167"/><xf/></cellXfs>'
    )
    rows = (
        "<row>" + cell("A1", 0, "s") + cell("B1", 1, "s") + cell("C1", 2, "s") + cell("D1", 3, "s") + "</row>"
        "<row>" + cell("A2", 4, "s") + cell("B2", 5, "s") + cell("C2", 6, "s") + cell("D2", 99, "s") + "</row>"
        "<row>" + cell("B3", 45000, style=1) + cell("C3", "1.5", "n", 2) + cell("D3", 7, style=3)
        + cell("E3", 45001, style=4) + cell("F3", 2, style=5) + cell("G3", 3, style=6) + cell("H3", 4, style=" 1 ") + "</row>"
        "<row>" + cell("A4", 1, "b") + cell("B4", " 0 ", "b") + cell("C4", "x", "b") + cell("D4", "#DIV/0!", "e")
        + cell("E4", "inline", "inlineStr") + cell("F4", "text", "str", formula="A1&amp;B1") + cell("G4", None, formula="SUM(A1:B1)") + "</row>"
        '<row s="1" customFormat="1">' + cell("A5", 5) + cell("B5", 6, style=2) + cell(None, 7) + cell("", 8) + "</row>"
        '<row s="1">' + cell("C6", 9) + cell("F6", 10) + "</row>"
        "<row/><row>" + cell("A8", "", formula="") + "</row>"
        "<row>" + cell("Z9", "far") + cell("B9", "back") + "</row>"
    )
    columns = (
        '<cols><col min="1" max="1" style="1"/><col min="6" max="1000000" style="4"/><col min="0" max="3" style="2"/>'
        '<col min="2" max="x" style="2"/></cols>'
        '<mc:AlternateContent><mc:Choice Requires="zz"><cols><col min="2" max="2" style="2"/></cols></mc:Choice>'
        '<mc:Fallback><cols><col min="3" max="3" style="2"/></cols></mc:Fallback></mc:AlternateContent>'
    )
    package(folder / "cells.xlsx", workbook(["Data", "Two_x0009_Words &amp; _x005F_x0041_", None, ""], [sheet(rows, columns), sheet(rows), sheet(""), sheet(rows)], strings, styles, '<workbookPr date1904=" true "/>'))
    gone = workbook(["Here", "Gone"], [sheet("<row>" + cell("A1", 1, style=1) + "</row>")], styles=styles)
    package(folder / "missing-sheet.xlsx", gone)
    package(folder / "no-relationships.xlsx", {"xl/workbook.xml": f'<workbook xmlns="{S}"><sheets><sheet name="A" id="x"/></sheets></workbook>'})
    package(folder / "columns.xlsx", workbook(["Wide", "After"], [sheet("<row>" + cell("A1", 1) + cell("SR1", 2) + cell("SS1", 3) + "</row><row>" + cell("A2", 4) + "</row>"), sheet("")]))
    package(folder / "only-wide.xlsx", workbook(["Wide"], [sheet("<row>" + cell("ZZZZZZZZZZZZZZZZZZZZ1", 2) + "</row>")]))
    many = "".join(f"<row>{cell(None, n)}</row>" for n in range(10_001))
    package(folder / "rows.xlsx", workbook(["Long"], [sheet(many)]), zipfile.ZIP_STORED)
    broken = workbook(["Bad", "Good"], ["<worksheet>", sheet("<row>" + cell("A1", 1) + "</row>")], styles="<cellXfs>")
    package(folder / "broken.xlsx", broken)
    package(folder / "nothing.xlsx", {"other.xml": "<a/>"})


def shape(body, kind=None, extra=""):
    placeholder = f'<p:nvPr><p:ph type="{kind}"/></p:nvPr>' if kind else "<p:nvPr/>"
    return f'<p:sp><p:nvSpPr><p:cNvPr id="2" name="s"{extra}/><p:cNvSpPr/>{placeholder}</p:nvSpPr><p:txBody>{body}</p:txBody></p:sp>'


def line(*runs):
    return "<a:p>" + "".join(runs) + "</a:p>"


def run(text, properties=""):
    return f"<a:r><a:rPr{properties}</a:r>".replace("</a:r>", f"<a:t>{text}</a:t></a:r>") if properties else f"<a:r><a:t>{text}</a:t></a:r>"


def slide(content, root="sld"):
    return f'<p:{root} xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}" xmlns:mc="{MC}"><p:cSld><p:spTree>{content}</p:spTree></p:cSld></p:{root}>'


def deck(slides, listed=None, first=None, notes={}):
    listed = listed or "".join(f'<p:sldId id="{255 + n}" r:id="rId{n}"/>' for n in range(1, len(slides) + 1))
    start = f' firstSlideNum="{first}"' if first is not None else ""
    found = {
        "ppt/presentation.xml": f'<p:presentation xmlns:p="{P}" xmlns:r="{R}"{start}><p:sldIdLst>{listed}</p:sldIdLst></p:presentation>',
        "ppt/_rels/presentation.xml.rels": relationships(*((f"rId{n}", "slide", f"slides/slide{n}.xml", "") for n in range(1, len(slides) + 1))),
    }
    for n, content in enumerate(slides, 1):
        found[f"ppt/slides/slide{n}.xml"] = content
    for n, content in notes.items():
        found[f"ppt/slides/_rels/slide{n}.xml.rels"] = relationships(
            ("rId1", "notesSlide", f"../notesSlides/notesSlide{n}.xml", ""),
            ("rId2", "notesSlide", "http://example.invalid/n.xml", ' TargetMode="External"'),
        )
        if content is not None:
            found[f"ppt/notesSlides/notesSlide{n}.xml"] = content
    return found


def presentations(folder):
    field = '<a:fld id="1" type="slidenum"><a:rPr/><a:t>&lt;number&gt;</a:t></a:fld>'
    title = shape(line(run("The title")), "title")
    body = shape(line(run("first"), "<a:br/>", run("second")) + line(run("x"), run("2", ' baseline="30000"/>'), run(" H"), run("2", ' baseline="-25000"/>'), run("O")) + line(field))
    table = "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>" + "".join(
        "<a:tr>" + "".join(f"<a:tc{attributes}><a:txBody>{line(run(text))}</a:txBody></a:tc>" for text, attributes in row) + "</a:tr>"
        for row in ((("a", ' gridSpan="2"'), ("covered", ' hMerge="1"')), (("b", ' rowSpan="2"'), ("c", "")), (("under", ' vMerge="true"'), ("d", "")))
    ) + "</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
    picture = '<p:pic><p:nvPicPr><p:cNvPr id="4" name="Picture 1" descr="A red &amp; blue chart" title="Chart"/></p:nvPicPr></p:pic>'
    hidden = shape(line(run("you cannot see me")), extra=' hidden="1"')
    symbol = shape(line(run("&#xF061;", '><a:sym typeface="Symbol"/></a:rPr>')) + line('<a:r><a:rPr><a:sym typeface="Symbol"/></a:rPr><a:t>&#xF0B3;</a:t></a:r>'))
    alternate = f'<mc:AlternateContent><mc:Choice Requires="p14">{shape(line(run("chosen")))}</mc:Choice><mc:Fallback>{shape(line(run("fallback")))}</mc:Fallback></mc:AlternateContent>'
    notes = slide(
        shape(line(run("slide image")), "sldImg") + shape(line(run("Say this.")), "body") + shape(line(field), "sldNum") + shape(line(run("date")), "dt"),
        "notes",
    )
    empty = slide(shape(line(field), "sldNum"), "notes")
    package(folder / "deck.pptx", deck([slide(title + body), slide(table + picture + hidden), slide(symbol + alternate)], first=5, notes={1: notes, 2: empty, 3: None}))
    listed = (
        f'<p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId9"/><p:sldId id="258" q:id="rId1" xmlns:q="{R}"/>'
        '<p:sldId id="259"/><p:notSlide r:id="rId1"/>'
    )
    package(folder / "order.pptx", deck([slide(title), slide(body)], listed=listed, first=" x "))
    package(folder / "broken.pptx", deck(["<p:sld>", slide(title)], notes={2: "<a>"}))
    package(folder / "nothing.pptx", {"other.xml": "<a/>"})
    package(folder / "nodes.pptx", deck([slide(title + shape(line(run("x")) * 70_000)), slide(body)]), zipfile.ZIP_STORED)


if __name__ == "__main__":
    samples(Path(sys.argv[1]))
