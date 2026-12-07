# Globber UI mockup

Static page with fake data: no wallet and no chain connection yet.

Deploy on Railway: New Project → Deploy from GitHub repo → this repo, then in the service's Settings set
**Root Directory** to `/ui-mockup` and generate a domain under Networking. The Dockerfile serves `index.html`
with Caddy on Railway's `$PORT`.
