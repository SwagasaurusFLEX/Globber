# Railway: set this service's Root Directory to /ui-mockup. Serves the static mockup on $PORT.
FROM caddy:2.8.4-alpine
COPY index.html /srv/index.html
CMD ["sh", "-c", "exec caddy file-server --root /srv --listen :${PORT:-8080}"]
