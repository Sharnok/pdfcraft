"""Generate original synthetic PDF editing fixtures. MIT OR Apache-2.0.
No external assets or Python packages. Coordinates use PDF default user space.
"""
from pathlib import Path
import zlib


def stream(data, dictionary=b""):
    if isinstance(data, str):
        data = data.encode("ascii")
    return (b"<< " + dictionary + b" /Length " + str(len(data)).encode()
            + b" >>\nstream\n" + data + b"\nendstream")


def write_pdf(path, objects):
    data = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = [0]
    for index, obj in enumerate(objects, 1):
        offsets.append(len(data))
        data.extend(f"{index} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(data)
    data.extend(f"xref\n0 {len(offsets)}\n0000000000 65535 f \n".encode())
    for offset in offsets[1:]:
        data.extend(f"{offset:010} 00000 n \n".encode())
    data.extend(f"trailer\n<< /Size {len(offsets)} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    path.write_bytes(data)


def worksheet(path):
    # Pages 1 and 2 deliberately share their content streams and nested Form.
    resources = b"/Resources << /Font << /F1 5 0 R >> /XObject << /Mark 8 0 R /Tile 10 0 R >> /Properties << /Layer 11 0 R >> >>"
    page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 480 600] " + resources + b" /Contents [6 0 R 7 0 R] "
    first = """BT /F1 24 Tf 42 536 Td (Patterns and shapes) Tj ET
BT /F1 13 Tf 42 490 Td (1. Describe the pattern.) Tj ET
BT /F1 13 Tf 42 385 Td (2. Compare these shapes.) Tj ET
0.16 0.20 0.29 RG 1.5 w
42 470 m 430 470 l S
[7 4] 0 d 42 448 m 430 448 l S
[1 3] 0 d 42 426 m 430 426 l S
[] 0 d 42 310 55 48 re S
q 0.18 0.50 0.60 rg 122 310 55 48 re f Q
q 1 0.18 -0.10 1 210 305 cm 0 0 52 32 re S Q
300 320 m 320 385 360 285 400 338 c S
q 0.3 g 42 225 m 58 264 l 74 225 l h 53 235 m 63 235 l 58 249 l h f* Q
BT /F1 13 Tf 100 235 Td (Label on a rule) Tj ET
100 239 m 194 239 l S
q 280 230 42 22 re W n 255 241 m 370 241 l S Q
/Artifact BMC 42 64 m 430 64 l S EMC
/OC /Layer BDC 400 220 12 12 re f EMC
q 1.5 0 0 1.5 55 120 cm /Mark Do Q
q 1.5 0 0 1.5 160 120 cm /Mark Do Q
q 34 0 0 34 275 125 cm /Tile Do Q
42 105 m"""
    second = """430 105 l S
BT /F1 11 Tf 235 38 Td (1) Tj ET"""
    form = b"/Type /XObject /Subtype /Form /BBox [0 0 40 30] "
    write_pdf(path, [
        b"<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [11 0 R] /D << /Order [11 0 R] /ON [11 0 R] >> >> >>",
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>", page + b">>", page + b"/Rotate 90 >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>", stream(first), stream(second),
        stream("q /Inner Do Q 3 22 m 36 22 l S", form + b"/Resources << /XObject << /Inner 9 0 R >> >>"),
        stream("0.22 0.38 0.70 rg 4 4 23 12 re f", form + b"/Resources << >>"),
        stream(bytes([48, 104, 138, 180, 204, 183, 180, 204, 183, 48, 104, 138]),
               b"/Type /XObject /Subtype /Image /ColorSpace /DeviceRGB /Width 2 /Height 2 /BitsPerComponent 8"),
        b"<< /Type /OCG /Name (Optional shape) >>",
    ])


def flattened(path):
    width, height = 200, 240
    pixels = bytes(55 if 20 < x < 180 and y in (60, 95, 130, 165) else 248
                   for y in range(height) for x in range(width))
    write_pdf(path, [
        b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 480] /Resources << /XObject << /Scan 5 0 R >> >> /Contents 4 0 R >>",
        stream("q 400 0 0 480 0 0 cm /Scan Do Q"),
        stream(zlib.compress(pixels), b"/Type /XObject /Subtype /Image /ColorSpace /DeviceGray /Width 200 /Height 240 /BitsPerComponent 8 /Filter /FlateDecode"),
    ])


if __name__ == "__main__":
    directory = Path(__file__).parent
    worksheet(directory / "worksheet.pdf")
    flattened(directory / "flattened.pdf")
