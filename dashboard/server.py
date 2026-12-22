"""Serve the Krypton site (landing page and docs) on $PORT, the way Railway expects. Static files only: no sign-in, no scanning, no data.

Pages:    GET /  and every file of the site folder (SITE_DIR, default ../site)       GET /healthz

Krypton itself runs on people's own machines (`krypton scan`); this server only hands out the pages that explain it.
"""

import mimetypes
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

HERE = Path(__file__).parent
mimetypes.add_type("text/javascript", ".js")
mimetypes.add_type("image/svg+xml", ".svg")
HEADERS = {
    "Cache-Control": "public, max-age=300",
    "X-Content-Type-Options": "nosniff",
    "Referrer-Policy": "no-referrer",
    # three.js from cdnjs (the landing page's tree), fonts from Google; nothing else, and the pages call no server
    "Content-Security-Policy": "default-src 'none'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; "
                               "script-src 'self' 'unsafe-inline' https://cdnjs.cloudflare.com; img-src 'self' data:; "
                               "connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
}


def site_dir() -> Path:
    """Where the site's files are: SITE_DIR, else the repository's site folder next to this one."""
    return Path(os.environ.get("SITE_DIR") or HERE.parent / "site").resolve()


class Handler(BaseHTTPRequestHandler):
    """Serves the files of `site` (bound by make_server) under clean addresses."""

    site = site_dir()

    def _send(self, status: int, body: bytes, kind: str) -> None:
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        for name, value in HEADERS.items():
            self.send_header(name, value)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def _inside(self, relative: str) -> Path | None:
        """The site file at `relative`, or None: nothing outside the site folder, no hidden files."""
        target = (self.site / relative).resolve()
        hidden = any(part.startswith(".") for part in Path(relative).parts)
        return None if hidden or self.site not in target.parents or not target.is_file() else target

    def _moved(self, location: str) -> None:
        """A permanent move to the clean address, keeping the query string."""
        query = urlsplit(self.path).query
        self.send_response(301)
        self.send_header("Location", location + (f"?{query}" if query else ""))
        self.send_header("Content-Length", "0")
        self.end_headers()

    def _file(self, path: str) -> None:
        """`/` is index.html, `/docs` is docs.html, and an old `/docs.html` link moves to `/docs`. Anything else is the site's 404 page."""
        relative = path.lstrip("/")
        if relative.endswith(".html") and self._inside(relative):
            clean = relative[: -len("index.html")] if relative.endswith("index.html") else relative[: -len(".html")]
            return self._moved("/" + clean)
        if relative == "" or relative.endswith("/"):
            relative += "index.html"
        elif not Path(relative).suffix and self._inside(relative + ".html"):
            relative += ".html"
        target = self._inside(relative)
        if target is None:
            missing = self._inside("404.html")
            if missing is None:
                return self._send(404, b"not found", "text/plain; charset=utf-8")
            return self._send(404, missing.read_bytes(), "text/html; charset=utf-8")
        kind = mimetypes.guess_type(target.name)[0] or "application/octet-stream"
        if kind.startswith("text/") or kind in ("application/javascript", "application/json"):
            kind += "; charset=utf-8"
        self._send(200, target.read_bytes(), kind)

    def _route(self) -> None:
        path = urlsplit(self.path).path
        if path == "/healthz":
            return self._send(200, b"ok", "text/plain; charset=utf-8")
        self._file(path)

    def do_GET(self) -> None:
        self._route()

    def do_HEAD(self) -> None:
        self._route()

    def log_request(self, code="-", size="-") -> None:
        """Log the path without its query string."""
        print(f"{self.address_string()} {self.command} {urlsplit(self.path).path} {code}", flush=True)

    def log_message(self, fmt: str, *args) -> None:
        print(f"{self.address_string()} {fmt % args}", flush=True)


def make_server(port: int, host: str = "0.0.0.0", site: Path | None = None) -> ThreadingHTTPServer:
    """A server for the given site folder."""
    return ThreadingHTTPServer((host, port), type("BoundHandler", (Handler,), {"site": (site or site_dir()).resolve()}))


def main() -> None:
    """Start the server from the environment (Railway sets PORT)."""
    port = int(os.environ.get("PORT", "8080"))
    print(f"serving {site_dir()} on 0.0.0.0:{port}", flush=True)
    make_server(port).serve_forever()


if __name__ == "__main__":
    main()
