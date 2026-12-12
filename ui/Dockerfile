# Railway: set this service's Root Directory to /ui. Serves the static site on $PORT.
# dist/app.js is built locally (npm run build) and committed, so no Node is needed here.
FROM caddy:2.8.4-alpine
COPY index.html style.css /srv/
COPY dist/app.js /srv/dist/app.js
CMD ["sh", "-c", "exec caddy file-server --root /srv --listen :${PORT:-8080}"]
