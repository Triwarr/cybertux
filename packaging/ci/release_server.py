"""A stand-in for GitHub's release pages, to test updating.

release_server.py <port> <version> <folder>: offers the files in the folder as that version.
"""
import hashlib
import http.server
import os
import socketserver
import sys

port, version, folder = int(sys.argv[1]), sys.argv[2], sys.argv[3]


class Handler(http.server.BaseHTTPRequestHandler):
    def answer(self, status, data=b"", **headers):
        self.send_response(status)
        for k, v in headers.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command == "GET":
            self.wfile.write(data)

    def do_GET(self):
        name = os.path.basename(self.path)
        if self.path == "/latest":
            self.answer(302, Location=f"http://127.0.0.1:{port}/tag/v{version}")
        elif self.path == f"/tag/v{version}":
            self.answer(200, b"release")
        elif self.path == f"/download/v{version}/SHA256SUMS.txt":
            sums = (f"{hashlib.sha256(self.read(f)).hexdigest()}  {f}\n" for f in sorted(os.listdir(folder)) if not f.endswith('.sig'))
            self.answer(200, "".join(sums).encode())
        elif self.path == f"/download/v{version}/{name}" and name in os.listdir(folder):
            self.answer(200, self.read(name))
        else:
            self.answer(404)

    do_HEAD = do_GET

    def read(self, name):
        with open(os.path.join(folder, name), "rb") as f:
            return f.read()


class Server(http.server.ThreadingHTTPServer):
    def server_bind(self):
        # Without looking up this computer's name, which macOS asks the user about.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "127.0.0.1", port


Server(("127.0.0.1", port), Handler).serve_forever()
