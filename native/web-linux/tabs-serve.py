"""The site that `try-tabs` and `scripts/mac-run` go to. Usage: tabs-serve.py [address to listen on]"""
import base64
import http.server
import sys
import time

HOME = """<!doctype html><title>Home</title>
<style>body{margin:0;font:16px sans-serif} a,button,input{position:absolute;left:10px;width:200px;height:30px}</style>
<a style="top:10px" href="/two">two</a>
<a style="top:50px" href="/two" target="_blank">new tab</a>
<button style="top:90px" onclick="window.open('/child')">open</button>
<button style="top:130px" onclick="document.title=prompt('Name?','lamp')">ask</button>
<a style="top:170px" href="/file">file</a>
<input style="top:210px" type=file accept=".txt" multiple onchange="read(this)">
<button style="top:250px" onclick="location='file:///etc/passwd'">leave</button>
<input style="top:290px" id=words>
<p style="position:absolute;top:340px">needle and needle</p>
<script>
window.open('/unasked');
document.querySelector('#words').oninput = e => document.title = 'typed ' + e.target.value;
async function read(of) { let all = []; for (const one of of.files) all.push(one.name + ':' + await one.text()); document.title = all.join(','); }
</script>"""

PAGES = {
    "/": HOME,
    "/two": "<!doctype html><title>Two</title><h1>Two",
    "/child": "<!doctype html><title>Child</title><button style='position:absolute;left:0;top:0;width:200px;height:200px' onclick=\"opener.document.title='from the child';window.close()\">x",
    "/unasked": "<title>unasked",
    "/flood": "<title>flood</title><script>let n=0;setInterval(()=>{for(let i=0;i<500;i++)document.title='flood '+(++n)},1);</script>",
    "/dark": "<title>?</title><script>const q=matchMedia('(prefers-color-scheme: dark)');const t=()=>document.title='dark '+q.matches;q.onchange=t;t()</script>",
    "/size": "<title>?</title><script>const t=()=>document.title=innerWidth+'x'+innerHeight+' '+document.visibilityState;onresize=document.onvisibilitychange=t;t()</script>",
    "/ask": "<title>ask</title><script>document.title='confirmed '+confirm('Sure?')</script>",
    "/many": "<title>many</title><style>*{margin:0}</style><button style='width:200px;height:200px' onclick=\"for(let i=0;i<30;i++)window.open('/two')\">x",
}


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def answer(self, code, body, **headers):
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        for name, value in {"Content_Type": "text/html; charset=utf-8", **headers}.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/file":
            name = 'attachment; filename="../../a b.txt"'
            self.answer(200, b"words of the file", Content_Disposition=name, Content_Type="text/plain")
        elif self.path == "/zip":
            self.answer(200, b"PK", Content_Type="application/zip")
        elif self.path == "/endless":
            self.send_response(200)
            self.send_header("Content-Type", "application/zip")
            self.end_headers()
            try:
                while True:
                    self.wfile.write(b"P" * 1000)
                    time.sleep(0.05)
            except OSError:
                self.close_connection = True
        elif self.path == "/cookie":
            had = self.headers.get("Cookie", "none")
            body = f"<title>had {had}</title>".encode()
            self.answer(200, body, Set_Cookie="kept=yes; Max-Age=9999")
        elif self.path == "/secret":
            given = self.headers.get("Authorization", "")
            if given == "Basic " + base64.b64encode(b"me:pass word").decode():
                self.answer(200, b"<title>let in</title>")
            else:
                self.answer(401, b"<title>not let in</title>", WWW_Authenticate='Basic realm="The door"')
        elif self.path in PAGES:
            self.answer(200, PAGES[self.path].encode())
        else:
            self.answer(404, b"<title>none</title>")

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer((sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1", 0), Site)
print(f"at port {server.server_port} now", flush=True)
server.serve_forever()
