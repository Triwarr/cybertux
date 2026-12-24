"""A stand-in for GitHub's release pages, to test updating.

release_server.py <port> <version> <folder> <program>: offers the files in the folder as that
version. The program (CyberTux) makes a key for this test and signs the release with it. The
public key goes into <folder>.pub, for CYBERTUX_UPDATE_TEST_KEY.
"""
import hashlib
import http.server
import os
import socketserver
import subprocess
import sys
import tempfile

port, version, folder, program = int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]


def read(name):
    with open(os.path.join(folder, name), "rb") as f:
        return f.read()


def sign(sums):
    """The signature of the list, and the public key for it."""
    with tempfile.TemporaryDirectory() as d:
        key, list_ = os.path.join(d, "key"), os.path.join(d, "SHA256SUMS.txt")
        subprocess.run([program, "--new-update-key", key], check=True)
        with open(key + ".pub") as f:
            public = f.read().strip()
        with open(list_, "wb") as f:
            f.write(sums)
        with open(key) as f:
            env = dict(os.environ, CYBERTUX_SIGNING_KEY=f.read(), CYBERTUX_UPDATE_TEST_KEY=public)
        subprocess.run([program, "--sign-update", version, list_], check=True, env=env)
        with open(list_ + ".sig", "rb") as f:
            return f.read(), public


sums = "".join(f"{hashlib.sha256(read(f)).hexdigest()}  {f}\n" for f in sorted(os.listdir(folder))).encode()
signature, public = sign(sums)
with open(folder.rstrip("/\\") + ".pub", "w") as f:
    f.write(public)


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
            self.answer(200, sums)
        elif self.path == f"/download/v{version}/SHA256SUMS.txt.sig":
            self.answer(200, signature)
        elif self.path == f"/download/v{version}/{name}" and name in os.listdir(folder):
            self.answer(200, read(name))
        else:
            self.answer(404)

    do_HEAD = do_GET


class Server(http.server.ThreadingHTTPServer):
    def server_bind(self):
        # Without looking up this computer's name, which macOS asks the user about.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "127.0.0.1", port


Server(("127.0.0.1", port), Handler).serve_forever()
