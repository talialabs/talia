"""What `try-tabs` needs for a tab on `localhost` of another computer, all on this one: a door as the
app has it (client/src/browser/door.rs), the page behind it, the same port of this computer, which is
never to be asked, and another site. Prints the ports, then what each of them was asked.
Usage: tabs-door.py <an address of this machine that is not loopback>"""
import base64
import hashlib
import socket
import struct
import sys
import threading

KEY = (b"talia", b"0123456789abcdef")
OTHER = sys.argv[1]

STEALS = """<!doctype html><title>?</title><script>
const all = [], to = 'localhost:PORT/stolen';
const one = (name, does) => new Promise(done => { const say = how => { all.push(name + ' ' + how); done() };
  setTimeout(() => say('nothing'), 3000); does(() => say('got'), () => say('nothing')) });
(async () => {
  await one('fetch', (yes, no) => fetch('http://' + to, {mode: 'no-cors'}).then(yes, no));
  await one('name', (yes, no) => fetch('http://app.localhost:PORT/stolen', {mode: 'no-cors'}).then(yes, no));
  await one('number', (yes, no) => fetch('http://127.0.0.1:PORT/stolen', {mode: 'no-cors'}).then(yes, no));
  await one('dots', (yes, no) => fetch('http://localhost..:PORT/stolen', {mode: 'no-cors'}).then(yes, no));
  await one('dotted socket', (yes, no) => { const s = new WebSocket('ws://app.localhost..:PORT/stolen'); s.onopen = yes; s.onerror = no });
  await one('redirect', (yes, no) => fetch('/leads/stolen', {mode: 'no-cors'}).then(yes, no));
  await one('script', (yes, no) => { const s = document.createElement('script'); s.onload = yes; s.onerror = no; s.src = 'http://' + to; document.head.append(s) });
  await one('socket', (yes, no) => { const s = new WebSocket('ws://' + to); s.onopen = yes; s.onerror = no });
  document.body.append(Object.assign(document.createElement('iframe'), {src: 'http://' + to}));
  await one('worker', (yes, no) => { const w = new Worker(URL.createObjectURL(new Blob(["fetch('http://" + to + "', {mode: 'no-cors'}).then(() => postMessage(1), () => postMessage(0))"])));
    w.onmessage = m => m.data ? yes() : no(); w.onerror = no });
  await new Promise(done => setTimeout(done, 1000));
  document.title = all.join(', ');
})()</script><body>"""

# Its frames try for ever.
TRIES = """<!doctype html><title>tries</title><body><script>
const tries = () => { document.querySelector('iframe')?.remove();
  document.body.append(Object.assign(document.createElement('iframe'), {src: 'http://localhost:PORT/tried'})) };
tries(); setInterval(tries, 2500)</script>"""

# A public page asks the local network, where only the door hears what gets through.
NEAR = """<!doctype html><title>?</title><script>
const all = [];
const one = (name, does) => new Promise(done => { const say = how => { all.push(name + ' ' + how); done() };
  setTimeout(() => say('nothing'), 2000); does(() => say('got'), () => say('nothing')) });
const fetches = (name, to) => one(name, (yes, no) => fetch(to, {mode: 'no-cors'}).then(yes, no));
(async () => {
  await fetches('number', 'http://192.168.77.1/near'); await fetches('hex', 'http://0xa000001/near');
  await fetches('six', 'http://[fd00::77]/near'); await fetches('name', 'http://printer.local/near');
  await fetches('word', 'http://router/near'); await fetches('redirect', '/leads-near');
  await one('picture', (yes, no) => Object.assign(new Image(), {onload: yes, onerror: no, src: 'http://10.1.2.3/near'}));
  await one('socket', (yes, no) => { const s = new WebSocket('ws://172.20.1.1/near'); s.onopen = yes; s.onerror = no });
  await one('worker', (yes, no) => { const w = new Worker(URL.createObjectURL(new Blob(["fetch('http://192.168.77.1/near', {mode: 'no-cors'}).then(() => postMessage(1), () => postMessage(0))"])));
    w.onmessage = m => m.data ? yes() : no(); w.onerror = no });
  document.body.append(Object.assign(document.createElement('iframe'), {src: 'http://192.168.77.1/near'}));
  await fetches('public', 'http://other.example/public');
  document.title = all.join(', ');
})()</script><body>"""

# A download that is led there, and one whose host is far back in its address.
TAKES = """<!doctype html><title>takes</title><a id=led download href="/leads/taken">a</a>
<a id=long download href="http://LONG@localhost:PORT/taken-long">b</a><script>
document.querySelector('#led').click(); setTimeout(() => document.querySelector('#long').click(), 1000)</script>"""

PAGE = """<!doctype html><title>?</title><script>
document.cookie = 'page=yes';
(async () => {
  const got = await (await fetch('/data')).text();
  const said = await new Promise(done => { const s = new WebSocket('ws://' + location.host + '/socket');
    s.onmessage = m => done(m.data); s.onerror = () => done('no') });
  document.title = [location.origin, got, said, isSecureContext].join(' ');
})()</script>"""

# It never rests, not even when it is left: neither itself nor its worker.
POLLS = """<!doctype html><title>polls</title><script>
setInterval(() => fetch('/poll'), 300);
const workers = navigator.serviceWorker;
if (workers) workers.register('/worker.js').then(() => document.title = 'polls with a worker');
else document.title = 'polls without a worker';
addEventListener('pagehide', () => { navigator.sendBeacon('/bye'); fetch('/bye', {method: 'POST', keepalive: true}) });
</script>"""
WORKER = """setInterval(() => fetch('/worker-poll'), 300);
const lives = new Promise(done => setTimeout(done, 60000));
oninstall = e => skipWaiting(); onactivate = e => { e.waitUntil(clients.claim()); };
onfetch = e => { e.waitUntil(lives); };"""


def say(*words):
    print(*words, flush=True)


def site(name, connection):
    with connection:
        if name == "own":
            say("own: knocked")
        head = b""
        while b"\r\n\r\n" not in head:
            got = connection.recv(65536)
            if not got:
                return
            head += got
        lines = head.split(b"\r\n")
        path = lines[0].split()[1].decode()
        headers = dict(line.split(b": ", 1) for line in lines[1:] if b": " in line)
        headers = {key.lower(): value for key, value in headers.items()}
        say(name, path)
        if b"upgrade" in headers:
            key = headers[b"sec-websocket-key"] + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            accept = base64.b64encode(hashlib.sha1(key).digest())
            connection.sendall(b"HTTP/1.1 101 x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                               b"Sec-WebSocket-Accept: " + accept + b"\r\n\r\n\x81\x05hello")
            connection.recv(100)
            return
        more = "Content-Type: text/html\r\n"
        code, body = "200 OK", f"<title>{name} {path}</title>"
        if path.startswith("/leads/"):
            code, body = "302 Found", ""
            more += f"Location: http://localhost:{PORT}/{path[7:]}\r\n"
        elif path == "/data":
            body = headers.get(b"cookie", b"none").decode()
        elif path == "/page":
            body = PAGE
        elif path.startswith("/polls"):
            body = POLLS
        elif path == "/worker.js":
            more, body = "Content-Type: text/javascript\r\n", WORKER
        elif path == "/never":
            connection.recv(1)
            return
        elif path == "/tries":
            body = TRIES.replace("PORT", str(PORT))
        elif path == "/leads-near":
            code, body = "302 Found", ""
            more += "Location: http://192.168.77.1/near\r\n"
        elif path == "/asks-near":
            body = NEAR
        elif path == "/takes":
            body = TAKES.replace("LONG", "a" * 16400).replace("PORT", str(PORT))
        elif path == "/steals":
            body = STEALS.replace("PORT", str(PORT))
        body = body.encode()
        connection.sendall(f"HTTP/1.1 {code}\r\n{more}Connection: close\r\n"
                           f"Content-Length: {len(body)}\r\n\r\n".encode() + body)


def door(connection):
    def read(count):
        got = b""
        while len(got) < count:
            more = connection.recv(count - len(got))
            if not more:
                raise EOFError
            got += more
        return got

    read(read(2)[1])
    connection.sendall(b"\x05\x02")
    read(1)
    key = (read(read(1)[0]), read(read(1)[0]))
    connection.sendall(b"\x01\x00" if key == KEY else b"\x01\x01")
    if key != KEY:
        say("door: wrong key")
        connection.close()
        return
    kind = read(4)[3]
    if kind == 3:
        host = read(read(1)[0]).decode()
    else:
        host = socket.inet_ntop(*((socket.AF_INET, read(4)) if kind == 1 else (socket.AF_INET6, read(16))))
    port = struct.unpack(">H", read(2))[0]
    say("door:", host, port)
    connection.sendall(b"\x05\x00\x00\x01" + bytes(6))
    site("other" if host == OTHER else "server", connection)


def quiet(what, connection):
    try:
        what(connection)
    except (OSError, EOFError):
        pass


def listens(address, what):
    server = socket.create_server((address, 0), backlog=50)

    def serve():
        while True:
            connection, _ = server.accept()
            threading.Thread(target=quiet, args=(what, connection), daemon=True).start()

    threading.Thread(target=serve).start()
    return server.getsockname()[1]


PORT = listens("127.0.0.1", lambda connection: site("own", connection))
print(f"ports own {PORT} other {listens(OTHER, lambda connection: site('other', connection))} "
      f"door {listens('127.0.0.1', door)} .", flush=True)
