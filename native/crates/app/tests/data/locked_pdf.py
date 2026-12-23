# Writes locked.pdf, the made-up lamp manual's first line under the password "horn" (the standard
# security handler, revision 2, RC4 of 40 bits): `python3 locked_pdf.py`.
import hashlib, pathlib, struct

PAD = bytes.fromhex("28bf4e5e4e758a4164004e56fffa01082e2e00b6d0683e802f0ca9fe6453697a")


def rc4(key, data):
    box, j = list(range(256)), 0
    for i in range(256):
        j = (j + box[i] + key[i % len(key)]) % 256
        box[i], box[j] = box[j], box[i]
    out, i, j = bytearray(), 0, 0
    for byte in data:
        i = (i + 1) % 256
        j = (j + box[i]) % 256
        box[i], box[j] = box[j], box[i]
        out.append(byte ^ box[(box[i] + box[j]) % 256])
    return bytes(out)


password, ident, rights = (b"horn" + PAD)[:32], hashlib.md5(b"the lamp").digest(), -4
owner = rc4(hashlib.md5(password).digest()[:5], password)
key = hashlib.md5(password + owner + struct.pack("<i", rights) + ident).digest()[:5]
user = rc4(key, PAD)


def locked(number, data):
    return rc4(hashlib.md5(key + struct.pack("<I", number)[:3] + b"\0\0").digest()[:10], data)


text = locked(4, b"BT /F 20 Tf 40 520 Td (The lamp of the lighthouse) Tj ET")
objects = [
    b"<< /Type /Catalog /Pages 2 0 R >>",
    b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 420 595] /Contents 4 0 R"
    b" /Resources << /Font << /F 5 0 R >> >> >>",
    b"<< /Length %d >>\nstream\n" % len(text) + text + b"\nendstream",
    b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    b"<< /Filter /Standard /V 1 /R 2 /P %d /O <%s> /U <%s> >>"
    % (rights, owner.hex().encode(), user.hex().encode()),
]
out, offsets = bytearray(b"%PDF-1.7\n"), []
for number, body in enumerate(objects, 1):
    offsets.append(len(out))
    out += b"%d 0 obj\n" % number + body + b"\nendobj\n"
table = len(out)
out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
for offset in offsets:
    out += b"%010d 00000 n \n" % offset
out += b"trailer\n<< /Size %d /Root 1 0 R /Encrypt 6 0 R /ID [<%s> <%s>] >>\n" % (
    len(objects) + 1,
    ident.hex().encode(),
    ident.hex().encode(),
)
out += b"startxref\n%d\n%%%%EOF\n" % table
pathlib.Path(__file__).with_name("locked.pdf").write_bytes(out)
