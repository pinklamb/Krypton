# Deploying the Krypton site (Docker, Railway)

The site is static: the landing page and the docs in `site/`, served by `dashboard/server.py`. It has no sign-in, keeps no data and
needs no secrets. Krypton itself is a command-line tool that scores code on each person's own machine, so there is no scoring server
to deploy.

## Railway

`railway.toml` at the repository root points Railway at `dashboard/Dockerfile`. No variables are needed; Railway sets `PORT`.

If the service still has variables from the old hosted scan (`GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET`, `GITHUB_APP_SLUG`,
`SESSION_SECRET`, `BASE_URL`, `KRYPTON_SCORE_URL`, `KRYPTON_SERVICE_TOKEN`), delete them: nothing reads them any more.

## Locally

```
docker build -f dashboard/Dockerfile -t krypton-site .
docker run --rm -p 8080:8080 krypton-site
```

Then open http://localhost:8080. Tests: `cd dashboard && python -m unittest test_server.py`.
