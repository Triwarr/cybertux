"""Local FTP, WebDAV and S3 servers for the CI self-test (works on Linux, Windows and macOS).
Usage: python test_servers.py <work-folder>   (runs until killed)"""
import os, socket, sys, threading

# Looking up this computer's name makes macOS ask whether that's allowed, in front of the window
# that's being tested.
socket.getfqdn = lambda name="": name or "localhost"

work = os.path.abspath(sys.argv[1])
ftp_root = os.path.join(work, "ftp"); dav_root = os.path.join(work, "dav")
os.makedirs(ftp_root, exist_ok=True); os.makedirs(dav_root, exist_ok=True)

def ftp():
    from pyftpdlib.authorizers import DummyAuthorizer
    from pyftpdlib.handlers import FTPHandler
    from pyftpdlib.servers import FTPServer
    a = DummyAuthorizer(); a.add_user("ftpuser", "Ftp!pass", ftp_root, perm="elradfmwMT")
    FTPHandler.authorizer = a
    FTPHandler.passive_ports = range(60000, 60100)
    FTPServer(("127.0.0.1", 2121), FTPHandler).serve_forever()

def dav():
    from cheroot import wsgi
    from wsgidav.wsgidav_app import WsgiDAVApp
    app = WsgiDAVApp({
        "provider_mapping": {"/": dav_root},
        "http_authenticator": {"domain_controller": None, "accept_basic": True, "accept_digest": False, "default_to_digest": False},
        "simple_dc": {"user_mapping": {"*": {"davuser": {"password": "Dav!pass"}}}},
        "verbose": 1,
    })
    wsgi.Server(("127.0.0.1", 8080), app).start()

def s3():
    from moto.server import ThreadedMotoServer
    ThreadedMotoServer(ip_address="127.0.0.1", port=5000).start()

for f in (ftp, dav, s3):
    threading.Thread(target=f, daemon=True).start()
print("test servers running", flush=True)
threading.Event().wait()
