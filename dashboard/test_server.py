"""The site server: clean addresses, the 404 page, nothing outside the site folder or hidden, and no other routes.

    python -m unittest dashboard/test_server.py      (from the repo root)
"""

import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

import server


class SiteServer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        site = Path(cls.folder.name) / "site"
        site.mkdir()
        (site / "index.html").write_text("home")
        (site / "docs.html").write_text("docs")
        (site / "404.html").write_text("missing")
        (site / ".env").write_text("secret")
        (Path(cls.folder.name) / "outside.txt").write_text("outside")
        cls.httpd = server.make_server(0, "127.0.0.1", site)
        cls.base = f"http://127.0.0.1:{cls.httpd.server_address[1]}"
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()
        cls.httpd.server_close()
        cls.folder.cleanup()

    def get(self, path, method="GET"):
        class NoRedirect(urllib.request.HTTPRedirectHandler):
            def redirect_request(self, *args):
                return None

        opener = urllib.request.build_opener(NoRedirect)
        try:
            reply = opener.open(urllib.request.Request(self.base + path, method=method))
            return reply.status, reply.read().decode(), reply.headers
        except urllib.error.HTTPError as error:
            return error.code, error.read().decode(), error.headers

    def test_pages(self):
        self.assertEqual(self.get("/")[:2], (200, "home"))
        self.assertEqual(self.get("/docs")[:2], (200, "docs"))
        self.assertEqual(self.get("/healthz")[:2], (200, "ok"))

    def test_old_links_move(self):
        status, _, headers = self.get("/docs.html?x=1")
        self.assertEqual((status, headers["Location"]), (301, "/docs?x=1"))

    def test_missing_hidden_and_outside(self):
        for path in ("/nope", "/.env", "/../outside.txt", "/api/scan", "/auth/github"):
            self.assertEqual(self.get(path)[:2], (404, "missing"), path)

    def test_no_posts(self):
        self.assertEqual(self.get("/", method="POST")[0], 501, "the site takes no input")

    def test_headers(self):
        headers = self.get("/")[2]
        self.assertIn("frame-ancestors 'none'", headers["Content-Security-Policy"])
        self.assertEqual(headers["X-Content-Type-Options"], "nosniff")


if __name__ == "__main__":
    unittest.main()
