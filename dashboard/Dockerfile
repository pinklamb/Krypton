# The Krypton site (landing page and docs) behind a tiny static Python server. No sign-in, no scanning: Krypton runs on people's own
# machines, and this only serves the pages that explain it.
#
#   docker build -f dashboard/Dockerfile -t krypton-site .        (from the repo root)
#   docker run --rm -p 8080:8080 krypton-site
#
# Railway: picked up through railway.toml at the repo root; Railway sets $PORT itself.
FROM python:3.13-slim

RUN useradd --create-home app
WORKDIR /app
COPY dashboard/server.py ./
COPY site ./site
USER app

ENV PORT=8080 PYTHONUNBUFFERED=1 PYTHONDONTWRITEBYTECODE=1 SITE_DIR=/app/site
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD python -c "import os,urllib.request; urllib.request.urlopen(f'http://127.0.0.1:{os.environ.get(\"PORT\",\"8080\")}/healthz', timeout=2)"
CMD ["python", "server.py"]
