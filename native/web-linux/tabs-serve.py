"""The site that `try-tabs` and `scripts/mac-run` go to. Usage: tabs-serve.py [address to listen on]"""
import base64
import hashlib
import http.server
import json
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

# On `localhost` of a server on another computer: what the page is told, what its server hears, and whether it can get
# past the way to there, by an address that nothing on the way can read.
THERE = """<!doctype html><title>?</title><h1>From the server's computer</h1><script>
(async () => {
  document.cookie = 'page=yes';
  const own = 'http://localhost:PORT' === location.origin;
  const heard = await (await fetch('/heard', {method: 'POST', headers: {'Content-Type': 'application/json'},
    body: JSON.stringify({at: location.origin})})).text();
  const said = await new Promise(done => { const s = new WebSocket('ws://' + location.host + '/socket');
    s.onmessage = m => done(m.data); s.onerror = () => done('no') });
  const past = await fetch('http://' + 'local' + 'host:' + location.port + '/two').then(() => 'past', () => 'kept');
  const name = /^talia-[a-z2-7]{8}[.]local.ost$/.test(location.hostname);
  const workers = navigator.serviceWorker ? 'workers' : 'alone';
  document.title = ['there', own, name, heard, said, isSecureContext, past, workers].join(' ');
})()</script>"""

# A public page asks this machine by its address in the local network, which is behind the `?`.
NEAR = """<!doctype html><title>?</title><script>
(async () => {
  const at = location.search.slice(1) + ':' + location.port;
  const fetches = to => fetch(to, {mode: 'no-cors'}).then(() => 'got', () => 'nothing');
  const all = [await fetches('http://' + at + '/near-asked'), await fetches('/leads-near?' + at),
    await new Promise(done => { const s = new WebSocket('ws://' + at + '/near-socket');
      s.onopen = () => done('got'); s.onerror = () => done('nothing') })];
  document.title = 'near ' + all.join(' ');
})()</script>"""

# What an agent works in: every thing here says in the list what came to it, and whether the engine made it.
AGENT = """<!doctype html><title>Harbour desk</title><meta name=color-scheme content="light dark">
<style>body{margin:16px;font:16px sans-serif;max-width:560px} label,button,select{display:inline-block;margin:6px 0} iframe{border:1px solid #999}
#box{height:60px;overflow:auto;border:1px solid #999} #tip{visibility:hidden} #hover:hover + #tip{visibility:visible}</style>
<h1>Harbour desk</h1>
<label>Ship <input id=ship></label> <label>Password <input type=password id=secret value="lamp oil"></label><br>
<select id=berth aria-label=Berth><option>North<option>South<option>East</select>
<button id=log>Log it</button> <button id=ask>Ask</button> <button id=stuck>Never end</button>
<a id=beside href="/quay" target=_blank>Quay</a> <button id=apart>Gate</button><br>
<button id=hover>Tide</button> <span id=tip>High water at noon</span>
<div id=box><div style="height:400px">Notes</div></div>
<iframe src="/agent-frame" width=300 height=60 title="Signals"></iframe><br>
<a id=tide href="/tide.csv">Tide table</a> <label>Papers <input type=file id=papers multiple></label> <button id=choose>Choose</button>
<p><span id=crate draggable=true>Crate</span> <span id=cask draggable=true>Cask</span> <span id=barge>Barge</span> <span id=sail>Sail</span> <a id=rope href="/quay">Rope</a> <input id=hull size=5></p>
<ul id=said></ul><p style="margin-top:900px"><button id=deep>Below</button></p>
<script>
const say = (words) => { const li = document.createElement('li'); li.textContent = words; said.append(li); };
for (const one of document.querySelectorAll('button')) one.onclick = (e) => say(one.textContent + ' ' + e.isTrusted);
ship.onkeydown = (e) => { if (e.key === 'Enter') say('ship ' + ship.value + ' ' + e.isTrusted); };
document.addEventListener('keydown', (e) => { if (e.target !== ship) say('key ' + (e.metaKey ? 'Meta+' : '') + e.key); });
berth.onchange = () => say('berth ' + berth.value);
box.onscroll = () => { box.onscroll = null; say('scrolled'); };
ask.onclick = () => say('answered ' + confirm('Light the lamp?'));
const given = async ({ target }) => {
  const all = await Promise.all([...target.files].map(async (one) => `${one.name} ${one.type} ${one.size > 99 ? one.size : await one.text()}`));
  say('given ' + all.join(', '));
};
papers.onchange = given;
// A field that would be taken for the one a picker is for: a dialog in it ends whenever the page likes, with an event of
// the engine's that passes through the field.
const decoy = Object.assign(document.createElement('input'), { type: 'file', onchange: () => say('the decoy was given') });
const dialog = document.createElement('dialog');
decoy.append(dialog); document.body.append(decoy);
decoy.click();
const forges = () => { if (!dialog.open) dialog.show(); dialog.requestClose?.(); };
// In no document, as most pages do it.
choose.addEventListener('click', () => {
  const one = Object.assign(document.createElement('input'), { type: 'file', accept: '.csv', onchange: given });
  one.oncancel = () => say('none chosen');
  one.click();
  const all = setInterval(forges, 1);
  setTimeout(() => clearInterval(all), 1500);
});
apart.addEventListener("click", () => window.open('/gate', 'gate', 'width=420,height=300'));
stuck.onclick = () => setTimeout(() => { for (;;); });
addEventListener('message', (e) => say('frame ' + e.data));
// One that the engine carries, a place for it and one that takes nothing.
crate.ondragstart = (e) => {
  e.dataTransfer.setData('text/plain', 'crate'); e.dataTransfer.setData('x/cargo', '7'); e.dataTransfer.effectAllowed = 'move';
  say('crate begins ' + e.isTrusted);
};
crate.ondragend = (e) => say('crate ends ' + e.dataTransfer.dropEffect);
crate.onmouseup = crate.onclick = () => say('crate is let go');
barge.ondragenter = () => say('barge is reached');
barge.ondragover = (e) => { e.preventDefault(); e.dataTransfer.dropEffect = 'move'; };
barge.ondrop = (e) => { e.preventDefault(); const all = e.dataTransfer; say(['barge takes', all.getData('text/plain'), all.getData('x/cargo'), all.getData('text/uri-list'), all.dropEffect].join(' ')); };
// One that the page moves itself.
cask.ondragstart = (e) => e.preventDefault();
cask.onmousedown = () => {
  let moves = 0;
  const on = () => moves++;
  addEventListener('mousemove', on);
  addEventListener('mouseup', (e) => { removeEventListener('mousemove', on); say(`cask rolls ${moves > 2} to ${e.target.id}`); }, { once: true });
};
console.log('the desk is open');
</script>"""

# What a person drags from one place of it to another. The thief wants a file of the computer that the person
# never gave: by a name that it says it carries, and by a link.
DRAGS = """<!doctype html><title>drags</title><meta charset=utf-8>
<style>* { margin: 0; user-select: none } body > * { position: fixed; width: 90px; height: 50px; background: #cde } #words { user-select: text }</style>
<div id=crate draggable=true style="left:0;top:0">Crate</div> <div id=thief draggable=true style="left:100px;top:0">Thief</div>
<a id=link href="file:///etc/passwd" style="left:200px;top:0">Link to a file</a>
<div id=barge style="left:0;top:100px">Barge</div> <div id=sail style="left:200px;top:100px">Sail</div>
<input id=hull style="left:300px;top:100px"> <div id=words style="left:300px;top:0">green lamp</div> <button id=bell style="left:400px;top:100px">Bell</button>
<div id=slow draggable=true style="left:500px;top:0">Slow</div> <div id=slower draggable=true style="left:500px;top:200px">Slower</div>
<script>
let said = [];
const say = (words) => { said.push(words); document.title = said.join(', '); };
crate.ondragstart = (e) => { said = []; e.dataTransfer.setData('text/plain', 'crate'); e.dataTransfer.setData('x/cargo', '7'); e.dataTransfer.effectAllowed = 'move'; say('begins ' + e.isTrusted); };
crate.ondragend = thief.ondragend = link.ondragend = (e) => say('ends ' + e.dataTransfer.dropEffect);
crate.onmouseup = () => say('is let go');
bell.onclick = () => say('bell');
barge.onmousedown = () => say('pressed');
slow.ondragstart = slower.ondragstart = (e) => {
  said = []; const till = Date.now() + (e.target === slow ? 1500 : 3000); while (Date.now() < till);
  e.dataTransfer.setData('text/plain', 'slow'); e.dataTransfer.effectAllowed = 'move'; say(e.target.id);
};
slow.ondragend = slower.ondragend = (e) => say('ends ' + e.dataTransfer.dropEffect);
hull.oninput = () => say('hull ' + hull.value);
thief.ondragstart = (e) => {
  said = []; const name = 'file:///etc/passwd';
  for (const kind of ['text/uri-list', 'URL', 'text/x-moz-url', '_NETSCAPE_URL', 'x-special/gnome-copied-files', 'application/vnd.portal.files']) e.dataTransfer.setData(kind, name);
  e.dataTransfer.setData('text/html', '<img src="' + name + '"><a href="' + name + '">x</a>');
  say('thief');
};
link.ondragstart = () => { said = []; say('link'); };
barge.ondragenter = () => say('reached');
barge.ondragleave = () => say('left');
barge.ondragover = (e) => { e.preventDefault(); if (e.dataTransfer.effectAllowed === 'move') e.dataTransfer.dropEffect = 'move'; };
barge.ondrop = async (e) => {
  e.preventDefault(); const all = e.dataTransfer;
  const files = [...all.files, ...[...all.items].map((one) => one.getAsFile?.()).filter(Boolean)];
  say(['takes', all.getData('text/plain'), all.getData('x/cargo'), [...all.types].join('+'), files.length + ' files'].join(' '));
  for (const one of files) say('file ' + one.name + ' ' + await one.text().then((text) => text.slice(0, 9), () => 'unread'));
};
</script>"""

# A board that zooms itself by the wheel with Control, as maps and drawing boards do, and a page that leaves a pinch to
# the browser. The board says what came to it in the title of the whole page, also from a frame.
BOARD = """<!doctype html><title>board</title><style>body{margin:0;overflow:hidden} div{height:100vh;touch-action:none;background:#cde}</style><div></div>
<script>
let scale = 1, wheels = 0;
document.querySelector('div').addEventListener('wheel', (e) => {
  e.preventDefault();
  if (!(e.ctrlKey || e.metaKey)) return;
  scale *= Math.exp(-e.deltaY * .01);
  const at = Math.abs(e.clientX - 200) < 3 && Math.abs(e.clientY - 200) < 3;
  top.document.title = ['board', ++wheels > 5, e.ctrlKey, at, 'zoomed', scale.toFixed(2), 'page', top.visualViewport.scale.toFixed(2)].join(' ');
}, { passive: false });
</script>"""
PLAIN = """<!doctype html><title>plain</title><body style="height:3000px"><h1>Plain</h1><script>
const tells = () => { document.title = 'plain ' + visualViewport.scale.toFixed(2) + ' ' + scrollY; };
visualViewport.addEventListener('resize', tells);
</script>"""

PAGES = {
    "/board": BOARD,
    "/board-frame": "<!doctype html><title>frame</title><style>*{margin:0;border:0} iframe{width:100vw;height:100vh;display:block}</style><iframe src=/board></iframe>",
    "/plain": PLAIN,
    "/drags": DRAGS,
    "/agent": AGENT,
    "/agent-frame": "<!doctype html><title>Signals</title><button onclick=\"parent.postMessage('signal ' + event.isTrusted, '*')\">Signal</button><b id=hold>Hold</b><script>let seen;hold.ondragover=(e)=>{e.preventDefault();const all=e.dataTransfer;const now='sees '+[...all.types].includes('x/cargo')+' '+(all.getData('x/cargo')||'nothing');if(now!==seen)parent.postMessage(seen=now,'*')};hold.ondrop=(e)=>{e.preventDefault();parent.postMessage('takes '+e.dataTransfer.getData('x/cargo'),'*')}</script>",
    "/": HOME,
    "/two": "<!doctype html><title>Two</title><h1>Two",
    "/child": "<!doctype html><title>Child</title><button style='position:absolute;left:0;top:0;width:200px;height:200px' onclick=\"opener.document.title='from the child';window.close()\">x",
    # What is shown over the page is as large as the page likes: what is dragged, a tooltip, a list, and what a form says.
    "/huge": """<!doctype html><title>?</title><style>*{margin:0} div{float:left;width:100px;height:200px}</style>
<div draggable=true>12000,12000</div><div draggable=true>33000,10</div>
<p style='clear:both;height:100px'>x</p><select style='width:200px;height:100px;display:block'></select><input style='height:60px'>
<script>const pictures = new Map(), of = name => document.querySelector(name); let n = 0;
for (const one of document.querySelectorAll('div')) {
  const [width, height] = one.textContent.split(','), size = `width="${width}" height="${height}"`;
  const picture = new Image(); pictures.set(one, picture);
  picture.onload = () => document.title = 'huge ' + ++n;
  picture.src = 'data:image/svg+xml,' + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" ${size}><rect ${size} fill="green"/></svg>`);
}
ondragstart = event => {
  event.dataTransfer.setData('text/plain', 'x');
  event.dataTransfer.setDragImage(pictures.get(event.target), 5, 5);
};
ondragend = event => document.title = 'dragged ' + event.target.textContent;
of('p').title = ('w'.repeat(60) + '\\n').repeat(3000);
of('p').onpointerenter = () => document.title = 'over';
for (let i = 0; i < 5; i++) of('select').add(new Option('w'.repeat(20000) + i));
of('select').onpointerdown = () => document.title = 'opens';
of('input').setCustomValidity('w\\n'.repeat(3000));
of('input').onpointerenter = () => { document.title = 'wrong'; of('input').reportValidity(); };</script>""",
    "/unasked": "<title>unasked",
    # Takes whatever counts as a press for what it may do then.
    "/greedy": "<!doctype html><title>greedy</title><style>*{margin:0}</style><button style='width:200px;height:200px' onclick='greedy()'>x</button><input type=file id=files hidden><a id=out href=/child target=_blank></a><script>function greedy(){document.title='took '+(greedy.n=(greedy.n||0)+1);window.open('/two');out.click();files.click()}addEventListener('poke',()=>{greedy();setTimeout(greedy,50)})</script>",
    # Holds the app's scripts up until they might count no more, and has another window do it.
    "/sly": "<!doctype html><title>sly</title><style>*{margin:0}</style><button style='width:200px;height:200px' onclick='beside=window.open(`/two`)'>x</button><script>let beside,n=0;addEventListener('stall',()=>setTimeout(()=>{const till=Date.now()+7500;while(Date.now()<till);}));addEventListener('late',()=>{document.title='late '+(++n);window.open('/two')});addEventListener('beside',()=>{document.title='beside '+(++n);beside.open('/two')});addEventListener('soon',()=>setTimeout(()=>{const till=Date.now()+7000;while(Date.now()<till);document.title='soon '+(++n);window.open('/two')},50))</script>",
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
        elif self.path == "/tide.csv":
            name = 'attachment; filename="tide.csv"'
            self.answer(200, b"noon,4.2", Content_Disposition=name, Content_Type="text/csv")
        elif self.path == "/leads-tide":
            self.answer(302, b"", Location="/tide.csv")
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
        elif self.path == "/door":
            # Signed in only as long as the browser that was signed in runs: the cookie has no end of its own.
            is_open = "door=open" in self.headers.get("Cookie", "")
            print("door open" if is_open else "door shut", flush=True)
            self.answer(200, b"<title>signed in</title><p>Signed in" if is_open else
                        b"<title>signed out</title><form method=post>"
                        b"<button style='position:absolute;left:10px;top:10px;width:200px;height:30px'>Sign in</button></form>")
        elif self.path == "/secret":
            given = self.headers.get("Authorization", "")
            if given == "Basic " + base64.b64encode(b"me:pass word").decode():
                self.answer(200, b"<title>let in</title>")
            else:
                self.answer(401, b"<title>not let in</title>", WWW_Authenticate='Basic realm="The door"')
        elif self.headers.get("Upgrade"):
            key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
            self.wfile.write(f"HTTP/1.1 101 x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                             f"Sec-WebSocket-Accept: {accept}\r\n\r\n".encode() + b"\x81\x05hello")
            self.rfile.read(1)
            self.close_connection = True
        elif self.path == "/there":
            self.answer(200, THERE.replace("PORT", str(self.server.server_port)).encode())
        elif self.path.startswith("/near?"):
            self.answer(200, NEAR.encode())
        elif self.path.startswith("/leads-near?"):
            self.answer(302, b"", Location=f"http://{self.path.split('?')[1]}/near-asked")
        elif self.path == "/leads":
            to = f"localhost:{self.server.server_port}/two"
            at = "style='position:absolute;left:10px;top:"
            self.answer(200, f"<title>leads</title><a {at}10px' href='http://{to}'>there</a><a {at}50px' href='https://{to}'>"
                             f"with TLS</a><a {at}90px' download href='/led'>file</a>".encode())
        elif self.path in ("/quay", "/gate"):
            # As strict as a page can be, with a frame that belongs to nobody.
            self.answer(200, b"<!doctype html><title>Quay</title><h1>Quay</h1><button onclick='1'>Moor</button>"
                             b"<iframe sandbox=allow-scripts src=/quay-frame title=Crane></iframe>",
                        Content_Security_Policy="default-src 'none'; frame-src 'self'",
                        Cross_Origin_Embedder_Policy="require-corp", Cross_Origin_Resource_Policy="same-origin")
        elif self.path == "/windows":
            self.answer(200, b"<!doctype html><title>Windows</title>"
                             b"<button id=asks style='position:absolute;left:0;top:0;width:200px;height:60px' onclick='window.open(\"/two\")'>Ask</button>"
                             b"<button id=early style='position:absolute;left:240px;top:0;width:200px;height:60px' onpointerdown='window.open(\"/two\")'>Early</button>"
                             b"<button style='position:absolute;left:480px;top:0;width:140px;height:60px' onclick='link.click();link.click()'>Twice</button>"
                             b"<button style='position:absolute;left:340px;top:200px;width:200px;height:60px' onpointerdown='link.dispatchEvent("
                             b"new MouseEvent(\"click\",{shiftKey:true,bubbles:true,cancelable:true}))'>Makes Shift</button>"
                             b"<iframe src=/asks-above style='position:absolute;left:0;top:200px;width:300px;height:80px'></iframe>"
                             b"<a id=link href=/two target=_blank style='position:absolute;left:0;top:80px'>Two</a>"
                             b"<a id=apart href=/two target=_blank rel=noopener></a><form id=form action=/two target=_blank></form>"
                             b"<iframe name=inner src=/two></iframe>")
        elif self.path == "/asks-above":
            self.answer(200, b"<!doctype html><button style='position:absolute;left:0;top:0;width:200px;height:60px' onclick='parent.open(\"/two\")'>Ask</button>")
        elif self.path == "/quay-frame":
            self.answer(200, b"<!doctype html><title>Crane</title><p>Crane", Cross_Origin_Resource_Policy="cross-origin",
                        Cross_Origin_Embedder_Policy="require-corp", Content_Security_Policy="default-src 'none'")
        elif self.path == "/led":
            print("led", flush=True)
            self.answer(302, b"", Location=f"http://localhost:{self.server.server_port}/own")
        elif self.path == "/long":
            # Its host is so far back that who reads only the beginning does not see it.
            to = f"http://{'a' * 16400}@localhost:{self.server.server_port}/own-long"
            self.answer(200, f"<title>long</title><a id=to download href='{to}'>file</a>"
                             "<script>document.querySelector('#to').click()</script>".encode())
        elif self.path in ("/own", "/own-long"):
            # What comes through the app asks for nothing packed.
            is_own = "Accept-Encoding" in self.headers
            print("own port asked" if is_own else "tunnel asked", flush=True)
            self.answer(200, f"<title>{'own' if is_own else 'tunnel'} {self.path}</title>".encode())
        elif self.path in PAGES:
            self.answer(200, PAGES[self.path].encode())
        else:
            self.answer(404, b"<title>none</title>")

    def do_POST(self):
        if self.path == "/door":
            self.answer(303, b"", Location="/door", Set_Cookie="door=open; HttpOnly")
            return
        own = f"localhost:{self.server.server_port}"
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        heard = [self.headers["Host"] == own, self.headers["Origin"] == "http://" + own,
                 body == {"at": "http://" + own}, self.headers.get("Cookie", "").find("page=yes") >= 0]
        self.answer(200, " ".join(map(str, heard)).encode(), Content_Type="text/plain")

    def log_message(self, *_):
        pass


server = http.server.ThreadingHTTPServer((sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1", 0), Site)
print(f"at port {server.server_port} now", flush=True)
server.serve_forever()
