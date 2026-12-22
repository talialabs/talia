"""Sample documents of our own, besides those upstream's tests build. All the
text in them is made up."""

import json
import random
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
    open_documents(folder)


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


NS = " ".join(
    f'xmlns:{prefix}="urn:oasis:names:tc:opendocument:xmlns:{name}:1.0"'
    for prefix, name in (
        ("office", "office"), ("text", "text"), ("table", "table"), ("draw", "drawing"), ("style", "style"),
        ("fo", "xsl-fo-compatible"), ("svg", "svg-compatible"), ("form", "form"), ("presentation", "presentation"),
    )
) + ' xmlns:drawooo="http://openoffice.org/2010/draw" xmlns:xlink="http://www.w3.org/1999/xlink"'


def odf(body, automatic="", faces=""):
    return f'<office:document-content {NS}><office:font-face-decls>{faces}</office:font-face-decls><office:automatic-styles>{automatic}</office:automatic-styles><office:body>{body}</office:body></office:document-content>'


def styled(name, properties, family="text", parent=None):
    up = f' style:parent-style-name="{parent}"' if parent else ""
    return f'<style:style style:name="{name}" style:family="{family}"{up}><style:text-properties {properties}/></style:style>'


def open_documents(folder):
    common = (
        styled("Hide", 'text:display="none"') + styled("Up", 'style:text-position="super 58%"')
        + styled("Down", 'style:text-position="-33% 58%"') + styled("Sym", 'style:font-name="S1"')
        + styled("Child", "", parent="Hide") + styled("Loop", "", parent="Loop2") + styled("Loop2", "", parent="Loop")
        + styled("Gone", 'text:display="none"', "paragraph")
    )
    named = f'<office:document-styles {NS}><office:font-face-decls><style:font-face style:name="S1" svg:font-family="Symbol"/></office:font-face-decls><office:styles>{common}</office:styles></office:document-styles>'
    automatic = (
        styled("T1", 'text:display="true"', parent="Hide") + styled("T2", 'style:text-position="0% 100%"', parent="Up")
        + styled("T3", "fo:font-family=\"'Symbol'\"") + styled("T4", "", parent="Child") + styled("T5", "", parent="Loop")
        + styled("P1", "", "paragraph", "Gone")
    )

    def span(style, text):
        return f'<text:span text:style-name="{style}">{text}</text:span>'

    spaces = '<text:p>  lead\n\t and <text:s/><text:s text:c="3"/> gap<text:tab/> tab <text:line-break/> next <text:span> </text:span> end  </text:p>'
    runs = f'<text:p>x{span("Up", "2")}{span("Down", "-3")}{span("Up", "+")} H{span("T2", "2")} {span("Sym", "&#xF061;")}{span("T3", "&#xF062;")} {span("Hide", "hidden" + span("T1", "shown"))}{span("T4", "gone")}{span("T5", "loop")}{span("T1", "back")}</text:p>'
    hidden = (
        '<text:p text:style-name="P1">styled away</text:p>'
        '<text:p>before<text:hidden-paragraph text:is-hidden="true"/></text:p>'
        '<text:p>kept<text:hidden-paragraph text:is-hidden="true"/><text:hidden-paragraph text:is-hidden="false"/></text:p>'
        '<text:section text:display="none"><text:p>section</text:p></text:section>'
        '<text:p>a<text:hidden-text text:is-hidden="true">no</text:hidden-text><text:hidden-text text:string-value="yes">old</text:hidden-text></text:p>'
        '<text:p>c<office:annotation><text:p>comment</text:p></office:annotation>d<draw:frame drawooo:display="printer"><draw:text-box><text:p>off</text:p></draw:text-box></draw:frame></text:p>'
    )
    notes = '<text:p>Claim<text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>first</text:p><text:p>second</text:p></text:note-body></text:note>. <text:ruby><text:ruby-base>base</text:ruby-base><text:ruby-text>reading</text:ruby-text></text:ruby></text:p>'
    drawings = (
        '<text:p>in<draw:frame text:anchor-type="as-char"><draw:image/><svg:title>chart.png</svg:title><svg:desc>Sales   by\nregion</svg:desc></draw:frame>line</text:p>'
        '<text:p>around<draw:frame text:anchor-type="paragraph"><draw:text-box><text:p>floating one</text:p><text:p>floating two</text:p></draw:text-box></draw:frame>text</text:p>'
        '<text:p>box<draw:custom-shape><text:p>inside</text:p><table:table><table:table-row><table:table-cell><text:p>cell</text:p></table:table-cell></table:table-row></table:table><text:p>last</text:p></draw:custom-shape></text:p>'
    )
    forms = (
        '<office:forms><form:form><form:checkbox form:id="c1" form:label="Agree" form:current-state="checked"/><form:radio form:id="r1" form:label="No" form:current-selected="false"/>'
        '<form:listbox form:id="l1"><form:option form:label="red" form:current-selected="true"/><form:option form:label="green"/><form:option form:label="blue" form:current-selected="true"/></form:listbox>'
        '<form:time form:id="t1" form:current-value="PT9H5M12.500S"/><form:time form:id="t2" form:current-value="P0D"/><form:date form:id="d1" form:current-value="0000-00-00"/>'
        '<form:text form:id="x1" form:current-value=" typed "/><form:fixed-text form:id="f1" form:label=" Label "/></form:form></office:forms>'
    )
    controls = "<text:p>" + "".join(f'<draw:control draw:control="{n}" text:anchor-type="as-char"/>' for n in ("c1", "r1", "l1", "t1", "t2", "d1", "x1", "f1", "missing")) + " <text:s/>after</text:p>"
    table = (
        '<table:table><table:table-column/><table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="2"><text:p>v</text:p></table:table-cell><table:table-cell table:number-columns-repeated="1000"/></table:table-row>'
        '<table:table-row><table:covered-table-cell/><table:table-cell office:value-type="percentage" office:value="0.5"/><table:table-cell office:value-type="currency" office:value="3" office:currency="EUR"/></table:table-row></table:table>'
    )
    headings = '<text:h text:outline-level="2">Two</text:h><text:h>One</text:h><text:list><text:list-item><text:p>item</text:p></text:list-item></text:list>'
    body = f"<office:text>{forms}{headings}{spaces}{runs}{hidden}{notes}{drawings}{controls}{table}</office:text>"
    package(folder / "rich.odt", {"content.xml": odf(body, automatic), "styles.xml": named})
    package(folder / "bad-styles.odt", {"content.xml": odf(f"<office:text>{runs}</office:text>", automatic), "styles.xml": named[:-10]})
    package(folder / "bad-repeat.odt", {"content.xml": odf('<office:text><text:p><text:s text:c="-1"/>x</text:p></office:text>')})
    package(folder / "many-spaces.odt", {"content.xml": odf('<office:text><text:p>a<text:s text:c="2000000"/>b</text:p></office:text>')})
    package(folder / "no-content.odt", {"styles.xml": named})
    package(folder / "nodes.odt", {"content.xml": odf("<office:text>" + "<text:p>n</text:p>" * 200_100 + "</office:text>")}, zipfile.ZIP_STORED)

    def sheet(name, rows):
        return f'<table:table table:name="{name}">{rows}</table:table>'

    def row(*cells, repeat=None):
        many = f' table:number-rows-repeated="{repeat}"' if repeat else ""
        return f"<table:table-row{many}>{''.join(cells)}</table:table-row>"

    def cell(text="", kind=None, value=None, extra=""):
        typed = f' office:value-type="{kind}" office:{kind if kind in ("string", "boolean", "date", "time") else ""}{"-value" if kind in ("string", "boolean", "date", "time") else "value"}="{value}"' if kind else ""
        return f"<table:table-cell{typed}{extra}>{f'<text:p>{text}</text:p>' if text else ''}</table:table-cell>"

    values = row(cell("shown", "float", 1), cell(kind="string", value="s"), cell(kind="boolean", value="true"), cell(kind="date", value="2001-02-03"), cell(kind="time", value="PT1H"), cell(kind="void", value="9"), cell(kind="float", value="2.5"))
    drawn = row(cell("a", extra=' table:number-columns-repeated="3"'), '<table:table-cell><draw:frame><draw:text-box><text:p>drawing</text:p></draw:text-box></draw:frame><text:p>b<draw:a>x</draw:a></text:p></table:table-cell>')
    package(folder / "values.ods", {"content.xml": odf("<office:spreadsheet>" + sheet("One\tTwo", values + drawn + row(cell(), repeat=1048000)) + sheet("  ", row(cell("x"))) + sheet("Empty", "") + "</office:spreadsheet>")})
    package(folder / "rows.ods", {"content.xml": odf("<office:spreadsheet>" + sheet("Long", row(cell("y"), repeat=10001)) + "</office:spreadsheet>")})
    package(folder / "columns.ods", {"content.xml": odf("<office:spreadsheet>" + sheet("Wide", row(cell("y", extra=' table:number-columns-repeated="513"'))) + "</office:spreadsheet>")})

    def frame(content, kind=None, layer=None):
        extra = (f' presentation:class="{kind}"' if kind else "") + (f' draw:layer="{layer}"' if layer else "")
        return f'<draw:frame{extra}><draw:text-box>{content}</draw:text-box></draw:frame>'

    fields = "<text:p>Slide <text:page-number>&lt;number&gt;</text:page-number> / <text:page-name>&lt;slide-name&gt;</text:page-name></text:p>"
    pages = (
        f'<draw:page draw:name="page1">{frame("<text:p>Title</text:p>", "title")}{frame(fields)}{frame("<text:p>unseen</text:p>", layer="secret")}'
        f'<presentation:notes><draw:page-thumbnail><text:p>thumb</text:p></draw:page-thumbnail>{frame("<text:p>number</text:p>", "page-number")}{frame("<text:p>Say &amp; show</text:p>", "notes")}</presentation:notes></draw:page>'
        f'<draw:page draw:name=" Named ">{frame(fields)}<presentation:notes>{frame("<text:p>date</text:p>", "date-time")}</presentation:notes></draw:page>'
    )
    layers = f'<office:document-styles {NS}><office:master-styles><draw:layer-set><draw:layer draw:name="secret" draw:display="printer"/><draw:layer draw:name="open" draw:display="always"/></draw:layer-set></office:master-styles></office:document-styles>'
    package(folder / "slides.odp", {"content.xml": odf(f"<office:presentation>{pages}</office:presentation>"), "styles.xml": layers})


# What a terminal leaves in saved output, in pieces to be shuffled.
TERMINAL = [
    "a", "bc", "loading ", " ", " 50%", "\t", "\r", "\n", "\r\n", "\b", "\u65e5", "\u00e9", "e\u0301", "\u0301", "\U0001F44D", "\u200d",
    "\x1b[K", "\x1b[1K", "\x1b[2K", "\x1b[J", "\x1b[0J", "\x1b[2J", "\x1b[3D", "\x1b[2C", "\x1b[5G", "\x1b[`", "\x1b[2a", "\x1b[99999D", "\x1b[99999C",
    "\x1b[s", "\x1b[u", "\x1b7", "\x1b8", "\x1bc", "\x1b[31m", "\x1b[0m", "\x1b[2X", "\x1b[2@", "\x1b[2P", "\x1b[P", "\x1b[3b", "\x1b[b", "\x1b[2I",
    "\x1b[99I", "\x1b[Z", "\x1b[E", "\x1b[F", "\x1b[1;4H", "\x1b[3f", "\x1b[?25l", "\x1b[0 q", "\x1b[\x003D",
    "\x1b]0;title\x07", "\x1b]0;t", "\x1b]8;;http://x\x1b\\", "\x1b\\", "\x1bP", "\x1b_x", "\x1b^", "\x1bX", "\x1b\x00P",
    "\x9b", "\x9bK", "\x9b2 q", "\x90", "\x9d", "\x9c", "\x9e", "\x1b", "\x1b[", "\x1b[1", "\x1b(0", "\x1b ", "\x1bE", "\x85",
    "\x18", "\x1a", "\x07", "\x00", "\x7f", "\x0c", "123;", "[", "]", ";", "?", "m", "K", "P",
]


def notebooks(folder):
    chance = random.Random(79)

    def soup(most):
        return "".join(chance.choice(TERMINAL) for _ in range(chance.randint(1, most)))

    def book(path, cells):
        (folder / path).write_text(json.dumps({"cells": cells, "nbformat": 4}), encoding="utf-8")

    def code(outputs, source="x"):
        return {"cell_type": "code", "source": source, "outputs": outputs}

    def stream(text, name="stdout"):
        return {"output_type": "stream", "name": name, "text": text}

    def shown(**data):
        return {"output_type": "display_data", "data": {key.replace("_", "/", 1): value for key, value in data.items()}}

    for number in range(40):
        most = 6 if number < 16 else 24 if number < 32 else 120
        book(f"stream{number:02}.ipynb", [code([stream(soup(most))]) for _ in range(20)])
    for number in range(8):
        book(f"plain{number}.ipynb", [code([
            shown(text_plain=soup(12)),
            {"output_type": "error", "ename": soup(3), "evalue": soup(3), "traceback": [soup(10), soup(10)]},
            stream([soup(5), soup(5)]), stream(soup(5)), stream(soup(5), "stderr"),
        ]) for _ in range(8)])
    long = ["\r".join(f"{step:3}%|{'#' * (step // 10)}" for step in range(101)), "a\tb\rcc", "wide \u65e5\u65e5\u65e5\rab", "\u0301x\ry", "1234567890\r\U0001F44D"]
    book("redraws.ipynb", [code([stream(line)]) for line in long])
    book("shapes.ipynb", [
        {"cell_type": "markdown", "source": ["# Title\n", "", 5, "text"]},
        {"cell_type": "odd", "source": None},
        "not a cell", None, [], {},
        {"source": "\x00"},
        code([None, 5, "text", [], {}, {"text": None}, {"text": "  "}, {"output_type": "stream", "text": "nameless\r1"}], ""),
        code([shown(text_plain="<IPython.core.display.Markdown object>", text_markdown="**md**"), shown(text_plain="<IPython.core.display.Markdown object>", text_markdown=" ")]),
        code([shown(text_plain=" ", text_markdown="m", text_latex="l"), shown(text_plain="<IPython.core.display.Math object>", text_latex="$x$")]),
        code([shown(application_json={"b": [1, 1.5, 1e300, -0.0, "\x00\ud800"], "1": True}), shown(text_plain="<IPython.core.display.JSON object>", application_json=None)]),
        code([shown(image_png="AAAA")]),
        code([stream("   "), stream("\n\n", "stderr"), stream("after\n\n\n"), shown(text_plain="next")]),
        {"cell_type": "raw", "source": "ends\n\n"},
        {"cell_type": "raw", "source": "pair \ud83d"},
        code([stream(["\ud83d", "\ude00"])], "\n"),
    ])
    book("long.ipynb", [code([stream("line\n" * 100000)]) for _ in range(3)])
    (folder / "none.ipynb").write_text('\ufeff{"cells": []}', encoding="utf-8")
    (folder / "bad.ipynb").write_text('{"cells": 1}', encoding="utf-8")


XHTML = "http://www.w3.org/1999/xhtml"
MATHML = "http://www.w3.org/1998/Math/MathML"
OPS = "http://www.idpf.org/2007/ops"
SVG = "http://www.w3.org/2000/svg"


def container(path="book.opf", kind="application/oebps-package+xml"):
    media = f' media-type="{kind}"' if kind else ""
    return f'<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="{path}"{media}/></rootfiles></container>'


def opf(items, spine):
    manifest = "".join("<item " + " ".join(f'{key.replace("_", "-")}="{value}"' for key, value in item.items()) + "/>" for item in items)
    refs = "".join(f'<itemref idref="{ref}"/>' for ref in spine)
    return f'<package xmlns="http://www.idpf.org/2007/opf"><manifest>{manifest}</manifest><spine>{refs}</spine></package>'


def page(body, root=""):
    return f'<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE html>\n<html xmlns="{XHTML}" xmlns:epub="{OPS}" xmlns:m="{MATHML}"{root}><head><title>unseen</title><style>p {{}}</style></head><body>{body}</body></html>'


def math(body, attributes=""):
    return f'<math xmlns="{MATHML}"{attributes}>{body}</math>'


def chapters(path, bodies, **extra):
    items = [{"id": f"c{n}", "href": f"c{n}.xhtml", "media_type": "application/xhtml+xml"} for n in range(len(bodies))]
    parts = {"META-INF/container.xml": container(), "book.opf": opf(items, [f"c{n}" for n in range(len(bodies))])}
    parts.update({f"c{n}.xhtml": body if body.startswith("<?xml") else page(body) for n, body in enumerate(bodies)})
    parts.update(extra)
    package(path, parts)


# Pieces of MathML to be nested in one another.
TOKENS = [
    "<mi>x</mi>", "<mi>lim</mi>", "<mi>f</mi>", "<mi> </mi>", "<mn>2</mn>", "<mn>1.</mn>", "<mn>.5</mn>", "<mn>10</mn>", "<mo>+</mo>",
    "<mo>=</mo>", "<mo>\u2211</mo>", "<mo>\u222b</mo>", "<mo movablelimits='false'>\u2211</mo>", "<mo largeop='true'>&#x2295;</mo>", "<mo>max</mo>",
    "<mo>\u2032</mo>", "<mo>\u2033</mo>", "<mo>\u00af</mo>", "<mo>\u203e</mo>", "<mo>\u2192</mo>", "<mo>^</mo>", "<mo form='postfix'>_</mo>",
    "<mo>~</mo>", "<mo accent='false'>\u02d9</mo>", "<mo>(</mo>", "<mo>)</mo>", "<mo>\u2061</mo>", "<mo>,</mo>", "<mo>;</mo>", '<mo>"</mo>',
    "<mtext>if </mtext>", "<mtext>a, b</mtext>", "<mtext>[empty]</mtext>", "<mtext></mtext>", "<mi>[em</mi>", "<mi>pty]</mi>",
    "<mspace/>", "<mspace width='1em'/>", "<mspace width='0em'/>", "<mspace width='thinmathspace'/>", "<mspace width='50%'/>",
    "<mphantom/>", "<none/>", "<mprescripts/>", "<maligngroup/>", "text", " ",
]
# Each with how many operands it is usually given.
SHAPES = [
    ("mrow", 0, ""), ("mstyle", 0, ""), ("mstyle", 0, " displaystyle='true'"), ("mstyle", 0, " accent='true' form='prefix'"), ("mpadded", 0, ""),
    ("semantics", 2, ""), ("mfrac", 2, ""), ("mfrac", 2, " linethickness='0'"), ("mfrac", 2, " linethickness='0.0pt'"), ("msup", 2, ""),
    ("msub", 2, ""), ("msubsup", 3, ""), ("munder", 2, ""), ("munder", 2, " accentunder='true'"), ("mover", 2, ""), ("mover", 2, " accent='false'"),
    ("munderover", 3, ""), ("msqrt", 0, ""), ("mroot", 2, ""), ("mphantom", 0, ""), ("mmultiscripts", 5, ""), ("mmultiscripts", 3, ""),
    ("mfenced", 2, ""), ("mfenced", 3, " open='[' close='' separators=';|'"), ("mfenced", 2, " open='' close='' separators=''"),
    ("mtable", 0, ""), ("mtable", 0, " displaystyle='true'"), ("mtr", 0, ""), ("mtd", 0, ""), ("mo", 0, ""), ("mn", 0, ""),
]


def expression(chance, depth):
    if depth == 0 or chance.random() < 0.45:
        return chance.choice(TOKENS)
    name, operands, attributes = chance.choice(SHAPES)
    if name == "mtable":
        rows = "".join(
            "<mtr>" + "".join(f"<mtd>{expression(chance, depth - 1)}</mtd>" for _ in range(chance.randint(0, 3))) + "</mtr>"
            for _ in range(chance.randint(0, 3))
        )
        return f"<mtable{attributes}>{rows}</mtable>"
    count = operands if operands and chance.random() < 0.9 else chance.randint(0, 4)
    inner = "".join(expression(chance, depth - 1) for _ in range(count))
    return f"<{name}{attributes}>{inner}</{name}>"


# Pieces of XHTML, opened and closed in any nesting.
BLOCKS = [
    ("p", ""), ("div", ""), ("span", ""), ("em", ""), ("ul", ""), ("ol", ""), ("li", ""), ("blockquote", ""), ("pre", ""), ("code", ""),
    ("h1", ""), ("h3", ""), ("nav", ""), ("main", ""), ("details", ""), ("summary", ""), ("center", ""), ("figure", ""), ("aside", ""),
    ("table", ""), ("thead", ""), ("tbody", ""), ("tfoot", ""), ("tr", ""), ("tr", ""), ("td", ""), ("td", " rowspan='2'"), ("td", " colspan='3'"),
    ("td", " rowspan='0'"), ("th", " rowspan=' +3x' colspan='0'"), ("caption", ""), ("sup", ""), ("sub", ""), ("ruby", ""), ("rt", ""),
    ("rp", ""), ("rtc", ""), ("a", " epub:type='x noteref'"), ("a", " role='doc-noteref'"), ("div", " hidden=''"),
    ("div", " hidden='until-found'"), ("span", " style='display:none'"), ("template", ""), ("del", ""), ("dl", ""), ("dt", ""), ("dd", ""),
]
INLINE = [
    "word", "two words ", " ", "\n", "\n\n\n", "1", "23", "\u22121", "+", "\u201e", "\u201c", ".", "(", "\u00ad",
    "&nbsp;", "&mdash;", "&alpha;", "&NotEqualTilde;", "&lt;", "&#x41;",
    "<br/>", "<hr/>", "<img alt='sign'/>", "<img alt='$'/>", "<img alt='  '/>", "<img src='x.png'/>", "<img alt='a picture.' style='visibility:hidden'/>",
    "<input type='checkbox'/>", "<input type='CHECKBOX' checked='checked'/>",
]


def soup(chance, depth):
    out = []
    for _ in range(chance.randint(1, 5)):
        roll = chance.random()
        if roll < 0.4 or depth == 0:
            out.append(chance.choice(INLINE))
        elif roll < 0.45:
            out.append(math(expression(chance, 3), " display='block'" if chance.random() < 0.3 else ""))
        else:
            name, attributes = chance.choice(BLOCKS)
            out.append(f"<{name}{attributes}>{soup(chance, depth - 1)}</{name}>")
    return "".join(out)


STYLES = [
    "display:none !important", "DISPLAY : NONE ! IMPORTANT ;", "display:none!important;display:block", "display:none !important; display:block !important",
    "all: initial !important", "display:none !important; all:unset!important", "color:red; display:none !important", "display:none",
    "content:';display:none !important'", "content:\";\" ; display:none !important", "/* display:none !important */", "display:/*x*/none !important",
    "background:url(a;b) ; display:none !important", "background:url(a b) ; display:none !important", "background:url('a) ; display:none !important",
    "background:myurl(;) ; display:none !important", "x:(;display:none !important)", "x:) ; display:none !important", "x:[;] ; display:none !important",
    "x:'a\n';display:none !important", "display\\:none !important", "x:url( ); display:none !important", "x:url(; display:none !important",
    "display:none !important /*", "display: !important; display:none !important", "xurl(/*) ; display:none !important */",
    "#url(') ; display:none !important", "display:none !important;x:url(\"y\")",
]


def books(folder):
    for number in range(6):
        chance = random.Random(1000 + number)
        chapters(folder / f"math{number}.epub", [
            "".join(f"<p>{n} {math(expression(chance, 4), chance.choice(['', ' display=' + chr(39) + 'block' + chr(39)]))} end</p>" for n in range(60))
            for _ in range(3)
        ] + ["<table><tr><td>" + math(expression(chance, 4)) + "</td><td>2</td></tr></table>" for _ in range(30)])
        chapters(folder / f"soup{number}.epub", [soup(chance, 6) for _ in range(40)])
    # Limits are beside an operator unless every script above holds it as a base.
    limits = "<munder><mo>\u2211</mo><mi>n</mi></munder>"
    places = [
        limits, f"<msub><mi>a</mi>{limits}</msub>", f"<msub>{limits}<mi>a</mi></msub>",
        f"<msub><msub><mi>a</mi><mrow>{limits}<mi>b</mi></mrow></msub><mi>c</mi></msub>",
        f"<mroot><mi>a</mi><mrow>{limits}<mi>b</mi></mrow></mroot>", f"<mfrac>{limits}<mi>a</mi></mfrac>",
        f"<mtable><mtr><mtd>{limits}</mtd></mtr></mtable>", f"<mstyle displaystyle='true'><msup><mi>a</mi><mrow>{limits}<mi>b</mi></mrow></msup></mstyle>",
    ]
    chapters(folder / "display.epub", ["".join(f"<p>{math(place, shown)}</p>" for place in places for shown in ("", " display='block'"))])
    chapters(folder / "styles.epub", ["".join(f'<p style="{style.replace(chr(34), "&quot;").replace(chr(10), "&#10;")}">{n}</p>' for n, style in enumerate(STYLES))])
    chapters(folder / "switch.epub", [
        f'<epub:switch><epub:case required-namespace="{MATHML}"><p>math</p></epub:case><epub:default><p>fallback</p></epub:default></epub:switch>'
        '<epub:switch><epub:case required-namespace="urn:other"><p>other</p></epub:case><epub:default><p>fallback</p></epub:default></epub:switch>'
        f'<epub:switch><epub:case required-namespace=" {SVG} " required-modules="x"><p>no</p></epub:case></epub:switch>'
        f'<epub:switch><epub:default><p>first default</p></epub:default><epub:case required-namespace="{SVG}"><p>then case</p></epub:case><epub:case required-namespace="{MATHML}"><p>second</p></epub:case></epub:switch>'
        '<switch><case><p>not OPS</p></case><default><p>shown too</p></default></switch>',
        f'<svg xmlns="{SVG}" viewBox="0 0 1 1"><title>Drawing</title><desc>About</desc><metadata>unseen</metadata><defs><text>unseen</text></defs><text>one</text><g><text><tspan>two</tspan></text><svg><text>three</text></svg></g><text> </text><text>four</text></svg><p>after<svg xmlns="{SVG}"><text>label</text></svg>tail</p>',
    ])
    # The names a package and its chapters can be found under.
    one = {"id": "a", "href": "a%20b.xhtml", "media_type": "application/xhtml+xml"}
    package(folder / "encoded.epub", {"META-INF/container.xml": container("O/b%20k.opf"), "O/b k.opf": opf([one], ["a"]), "O/a b.xhtml": page("<p>decoded</p>")})
    package(folder / "literal.epub", {"META-INF/container.xml": container("b%20k.opf"), "b%20k.opf": opf([one], ["a"]), "a%20b.xhtml": page("<p>literal</p>")})
    package(folder / "percent.epub", {"META-INF/container.xml": container("100%.opf"), "100%.opf": opf([{**one, "href": "5%.xhtml#x"}], ["a"]), "5%.xhtml": page("<p>percent</p>")})
    package(folder / "padded.epub", {"META-INF/container.xml": container(" p.opf "), " p.opf ": opf([one], ["a"]), "a b.xhtml": page("<p>padded</p>")})
    package(folder / "dotted.epub", {"META-INF/container.xml": container("./x/../O/p.opf"), "O/p.opf": opf([{**one, "href": "../O/./c.xhtml?q"}], ["a"]), "O/c.xhtml": page("<p>dotted</p>")})
    for name, kind in (("unnamed", ""), ("typed", "application/oebps-package+xml"), ("foreign", "text/plain")):
        package(folder / f"{name}.epub", {"META-INF/container.xml": container("PACKAGE", kind), "PACKAGE": opf([one], ["a"]), "a b.xhtml": page("<p>found</p>")})
    package(folder / "nowhere.epub", {"META-INF/container.xml": container(" "), "a.xhtml": page("<p>x</p>")})
    package(folder / "empty.epub", {"other.txt": "x"})
    items = [
        {"id": "data", "href": "a.pdf", "media_type": "application/pdf", "fallback": "text"},
        {"id": "text", "href": "t.bin", "media_type": "APPLICATION/XHTML+XML "},
        {"id": "gone", "href": "none.xhtml", "media_type": "application/xhtml+xml", "fallback": "text"},
        {"id": "loop", "href": "l.pdf", "media_type": "application/pdf", "fallback": "back"},
        {"id": "back", "href": "b.pdf", "media_type": "application/pdf", "fallback": "loop"},
        {"id": "plain", "href": "plain.txt", "media_type": "text/plain"},
        {"id": "bare", "href": "t.bin"},
        {"id": "kept", "href": "k.xml", "media_type": "text/x", "fallback": "text"},
        {"id": "text", "href": "t.bin", "media_type": "application/xhtml+xml"},
        {"id": "broken", "href": "broken.xhtml", "media_type": "application/xhtml+xml"},
        {"href": "t.bin"},
    ]
    package(folder / "fallbacks.epub", {
        "META-INF/container.xml": container(), "book.opf": opf(items, ["data", "gone", "loop", "plain", "bare", "kept", "text", "text", "broken", "nobody", " data ", ""]),
        "t.bin": page("<p>fallback text</p>"), "plain.txt": "<p>as it is</p>", "k.xml": page("<p>an XML name</p>"), "broken.xhtml": "<html><p>",
        "l.pdf": "x", "a.pdf": "x",
    })


def formulas(folder):
    drawing = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"

    def object_(href):
        return f'<draw:frame><draw:object xlink:href="{href}" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:draw="{drawing}"/></draw:frame>'

    chance = random.Random(2000)
    hrefs = [f"./Object {n}" for n in range(40)]
    parts = {f"Object {n}/content.xml": math(f"<semantics>{expression(chance, 4)}<annotation encoding='StarMath 5.0'>unseen</annotation></semantics>") for n in range(40)}
    parts["Object x/content.xml"] = math("<mi>x</mi>")
    parts["Object chart/content.xml"] = f'<office:document-content {NS}/>'
    parts["Object bad/content.xml"] = "<math><mi>"
    parts["Object html/content.xml"] = f'<math xmlns="{MATHML}"><mi>&alpha;</mi><mn>&nbsp;2</mn></math>'
    hrefs += ["Object x", "object X/", "./Object chart", "./Object bad", "./Object html", "./Object x", "./none", "", "."]
    text = "".join(f"<text:p>{n} a{object_(href)}b</text:p>" for n, href in enumerate(hrefs))
    text += f'<text:p>x<text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>{object_("Object x")}</text:p></text:note-body></text:note></text:p>'
    text += f'<table:table><table:table-row><table:table-cell><text:p>{object_("Object 1")}</text:p></table:table-cell></table:table-row></table:table>'
    package(folder / "formulas.odt", {"content.xml": odf(f"<office:text>{text}</office:text>"), **parts})
    pages = "".join(f'<draw:page draw:name="page{n + 1}">{object_(href)}{object_("Object x")}</draw:page>' for n, href in enumerate(hrefs))
    package(folder / "formulas.odp", {"content.xml": odf(f"<office:presentation>{pages}</office:presentation>"), **parts})


if __name__ == "__main__":
    samples(Path(sys.argv[1]))
    notebooks(Path(sys.argv[1]))
    books(Path(sys.argv[1]))
    formulas(Path(sys.argv[1]))
