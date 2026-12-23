# A stand-in for the device hub, for tests: one Android emulator, of which only the pictures are
# real: screenshots, and video.h264 over and over. It writes what it was asked into hub.log and runs
# nothing.
#
#   devices.py <port> <folder>
import base64
import hashlib
import json
import os
import struct
import sys
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
FOLDER = sys.argv[2]
GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
FOLD = {"supported": True, "posture": "opened", "hingeAngle": 180}
DEVICE = {
    "id": "emulator-5554",
    "name": "Pixel_9",
    "version": "Android 16",
    "platform": "android",
    "booted": True,
    "physical": False,
}


def note(line):
    with open(os.path.join(FOLDER, "hub.log"), "a", encoding="utf-8") as log:
        log.write(line + "\n")


def chunk(kind, data):
    check = struct.pack(">I", zlib.crc32(kind + data))
    return struct.pack(">I", len(data)) + kind + data + check


def png(width, height):
    """A screen in two colours."""
    top = b"\x00" + bytes([30, 90, 200]) * width
    bottom = b"\x00" + bytes([240, 200, 40]) * width
    rows = top * (height // 2) + bottom * (height - height // 2)
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


SCREEN = png(90, 200)


class Hub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self, body, kind="application/json", status=200):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.headers.get("Upgrade", "").lower() == "websocket":
            self.socket()
            return
        path = self.path.split("?")[0]
        if path == "/readyz":
            self.answer(b"ok", "text/plain")
        elif path == "/api/devices":
            self.answer({"simulators": [], "emulators": [DEVICE]})
        elif path == "/vendor/serve-emu/api/accessibility":
            root = {"bounds": {"left": 0, "top": 0, "right": 90, "bottom": 200}}
            lamp = {"bounds": {"left": 9, "top": 20, "right": 45, "bottom": 60}, "id": 1,
                    "text": "Lamp", "className": "android.widget.Button"}
            self.answer({"nodes": [root, lamp]})
        elif path == "/vendor/serve-emu/api/fold":
            self.answer({"ok": True, "fold": FOLD})
        elif path == "/vendor/serve-emu/health":
            self.answer({"ok": True, "status": "streaming"})
        else:
            self.answer({}, status=404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        note("POST " + self.path)
        path = self.path.split("?")[0]
        if path == "/vendor/serve-emu/api/screenshot":
            self.answer(SCREEN, "image/png")
        elif path == "/vendor/serve-emu/api/fold":
            FOLD["posture"] = json.loads(body)["posture"]
            FOLD["hingeAngle"] = 0 if FOLD["posture"] == "closed" else 180
            self.answer({"ok": True, "fold": FOLD})
        elif path == "/api/devices/boot":
            self.answer({"ok": True, "serial": DEVICE["id"]})
        elif path == "/api/devices/shutdown":
            self.answer({"ok": True})
        else:
            self.answer({}, status=404)

    def video(self, writing):
        """The access units, ten a second, from the start again after the last."""
        with open(os.path.join(FOLDER, "video.h264"), "rb") as file:
            stream = file.read()
        delimiter = b"\x00\x00\x00\x01\x09"
        units = [delimiter + unit for unit in stream.split(delimiter) if unit]
        at = 0
        while units:
            unit = units[at % len(units)]
            key = 1 if at % len(units) == 0 else 0
            message = b"SEMU" + bytes([1, key]) + bytes(10) + unit
            if len(message) < 126:
                head = bytes([0x82, len(message)])
            elif len(message) < 65536:
                head = bytes([0x82, 126]) + struct.pack(">H", len(message))
            else:
                head = bytes([0x82, 127]) + struct.pack(">Q", len(message))
            try:
                with writing:
                    self.wfile.write(head + message)
            except (OSError, ValueError):
                return
            at += 1
            time.sleep(0.1)

    def socket(self):
        key = self.headers["Sec-WebSocket-Key"] + GUID
        accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept)
        self.end_headers()
        note("socket " + self.path)
        self.close_connection = True
        writing = threading.Lock()
        if "frame-meta=1" in self.path:
            threading.Thread(target=self.video, args=(writing,), daemon=True).start()
        while True:
            head = self.rfile.read(2)
            if len(head) < 2:
                return
            kind, length = head[0] & 0x0F, head[1] & 0x7F
            if length == 126:
                length = struct.unpack(">H", self.rfile.read(2))[0]
            elif length == 127:
                length = struct.unpack(">Q", self.rfile.read(8))[0]
            mask = self.rfile.read(4) if head[1] & 0x80 else bytes(4)
            data = self.rfile.read(length)
            data = bytes(byte ^ mask[at % 4] for at, byte in enumerate(data))
            if kind == 8:
                return
            if kind == 9:
                with writing:
                    self.wfile.write(bytes([0x8A, len(data)]) + data)
            elif kind in (1, 2):
                note("input " + data.decode("utf-8", "replace"))


def watch_parent():
    """Ends with the server, which a test kills without a word, or after five minutes."""
    parent = os.getppid()
    for _ in range(600):
        time.sleep(0.5)
        if os.getppid() != parent:
            break
    os._exit(0)


server = ThreadingHTTPServer(("127.0.0.1", PORT), Hub)
server.daemon_threads = True
threading.Thread(target=watch_parent, daemon=True).start()
print(f"  Local: http://localhost:{PORT}/?token=hub-token", flush=True)
server.serve_forever()
