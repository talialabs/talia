"""GitHub for get.rs, over https on this machine: what each address answers is in
routes.json of the folder that is named, by host and path. An answer that hangs
says so on the standard output."""
import http.server, json, os, ssl, sys, threading

folder = sys.argv[1]


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        asked = self.headers["host"].removesuffix(":443") + self.path
        with open(os.path.join(folder, "asked"), "a") as file:
            file.write(asked + "\n")
        with open(os.path.join(folder, "routes.json")) as file:
            route = json.load(file).get(asked, {"status": 404})
        body = b""
        if "file" in route:
            with open(os.path.join(folder, route["file"]), "rb") as file:
                body = file.read()
        self.send_response(route.get("status", 200))
        if "location" in route:
            self.send_header("location", route["location"])
        self.send_header("content-length", str(len(body)))
        self.send_header("connection", "close")
        self.end_headers()
        if route.get("cut") or route.get("hangs"):
            self.wfile.write(body[:10])
            self.wfile.flush()
            if route.get("hangs"):
                print("hanging", flush=True)
                threading.Event().wait()
        else:
            self.wfile.write(body)
        self.close_connection = True

    def log_message(self, *arguments):
        pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(os.path.join(folder, "cert.pem"), os.path.join(folder, "key.pem"))
server.socket = context.wrap_socket(server.socket, server_side=True)
server.handle_error = lambda *arguments: None
print(server.server_address[1], flush=True)
server.serve_forever()
