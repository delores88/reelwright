"""Local test origin only (src/tests.rs, Origin). It needs the Python cryptography package,
importable in isolated mode: the tests run it as `python -I`, which leaves out the user
site-packages and every PYTHON* variable. RW_TEST_PYTHON names the python to use; see README.md
beside this file."""
import datetime
import ipaddress
import json
import ssl
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

try:
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import NameOID
except ImportError as error:
    # In place of the port: src/tests.rs reads this line and says which python this was and what to do.
    print("no-cryptography", sys.executable, sys.version.split()[0], error, sep="\t", flush=True)
    sys.exit(3)

root = Path(sys.argv[1])
root_key = ec.generate_private_key(ec.SECP256R1())
leaf_key = ec.generate_private_key(ec.SECP256R1())
now = datetime.datetime.now(datetime.timezone.utc)

def certificate(name, key, issuer, signing_key, ca):
    cert = (x509.CertificateBuilder().subject_name(name).issuer_name(issuer)
            .public_key(key.public_key()).serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(minutes=5))
            .not_valid_after(now + datetime.timedelta(days=1))
            .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True))
    if not ca:
        cert = cert.add_extension(x509.SubjectAlternativeName(
            [x509.IPAddress(ipaddress.ip_address("127.0.0.1")), x509.DNSName("localhost")]), False)
    return cert.sign(signing_key, hashes.SHA256()).public_bytes(serialization.Encoding.PEM)

ca = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Reelwright ephemeral test CA")])
leaf = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Loopback fixture")])
(root / "ca.pem").write_bytes(certificate(ca, root_key, ca, root_key, True))
(root / "leaf.pem").write_bytes(certificate(leaf, leaf_key, ca, root_key, False))
(root / "server.key").write_bytes(leaf_key.private_bytes(serialization.Encoding.PEM,
    serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))

lock = threading.Lock()


class Origin(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        name = self.path.lstrip("/")
        value = self.headers.get("Range", "")
        with lock, (root / "requests.jsonl").open("a", encoding="utf-8") as out:
            print(json.dumps([name, value]), file=out)
        if name == "failed":
            self.send_error(503)
            return
        if name == "redirect":
            self.send_response(307)
            self.send_header("Location", f"https://localhost:{self.server.server_port}/slow?fixture=opaque")
            self.end_headers()
            return
        if name == "slow?fixture=opaque":
            name = "slow"
        if name not in {"raw", "slow", "bad", "zip", "base"}:
            self.send_error(404)
            return
        data = (root / ("raw" if name in {"slow", "bad"} else name)).read_bytes()
        if name == "bad":
            data = bytes(b ^ 1 for b in data)
        offset = int(value.removeprefix("bytes=").removesuffix("-")) if value else 0
        self.send_response(206 if value else 200)
        if value:
            self.send_header("Content-Range", f"bytes {offset}-{len(data)-1}/{len(data)}")
        self.send_header("Content-Length", str(len(data)-offset))
        self.end_headers()
        try:
            for i in range(offset, len(data), 8192):
                self.wfile.write(data[i:i+8192])
                if name == "slow":
                    time.sleep(.018)
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            pass

server = ThreadingHTTPServer(("127.0.0.1", 0), Origin)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(root / "leaf.pem", root / "server.key")
(root / "server.key").unlink()
server.socket = tls.wrap_socket(server.socket, server_side=True)
print(server.server_port, flush=True)
server.serve_forever()
