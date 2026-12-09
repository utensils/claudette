import http.server, sys, socketserver
log = open(sys.argv[2], "a", buffering=1)
class H(http.server.BaseHTTPRequestHandler):
    def _hit(self):
        log.write(f"{self.command} {self.path} origin={self.headers.get('Origin')} referer={self.headers.get('Referer')}\n")
        self.send_response(200); self.send_header("Content-Type","text/html"); self.send_header("Access-Control-Allow-Origin","*"); self.end_headers()
        self.wfile.write(b"<p>escaped</p>")
    do_GET = do_POST = do_HEAD = do_OPTIONS = _hit
    def log_message(self, *a): pass
socketserver.TCPServer.allow_reuse_address = True
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
