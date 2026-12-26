"""The upload side of the stand-in: accepts a recording and returns one word."""
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def out(self, o):
        b = json.dumps(o).encode(); self.send_response(200); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def go(self):
        assert self.headers["Authorization"] == "Bearer test-key"
        n = int(self.headers.get("Content-Length") or 0); body = self.rfile.read(n) if n else b""
        if self.headers.get("Transfer-Encoding") == "chunked":
            while (k := int(self.rfile.readline(), 16)): body += self.rfile.read(k); self.rfile.readline()
            self.rfile.readline()
        print(self.command, self.path, len(body), b"fLaC" in body, flush=True)
        p = self.path
        if p.endswith("/transcript"): self.out({"tokens": [{"text": " नमस्ते", "start_ms": 100, "end_ms": 400, "confidence": 0.9, "speaker": "1"}]})
        elif p == "/v1/transcriptions/t1" and self.command == "GET": self.out({"id": "t1", "status": "completed"})
        else: self.out({"id": "f1" if "files" in p else "t1"})
    do_GET = do_POST = do_DELETE = go
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
