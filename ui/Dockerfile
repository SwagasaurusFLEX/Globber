# Railway: this service's Root Directory is /ui. One Node server serves the static site and /api/upload
# (coin images + metadata to IPFS through Filebase, paid by Globber). The server has no npm dependencies.
# dist/app.js is built locally (npm run build) and committed, so the image needs no build step.
# Set on Railway (the service's own Variables): FILEBASE_KEY, FILEBASE_SECRET, FILEBASE_BUCKET, FILEBASE_GATEWAY,
# and NETWORK (devnet | mainnet). PORT is Railway's.
FROM node:22-alpine
WORKDIR /srv
COPY index.html style.css ./
COPY dist/app.js dist/app.js
COPY fonts fonts/
COPY server/server.mjs server/filebase.mjs server/
ENV HOST=0.0.0.0 NODE_ENV=production
USER node
CMD ["node", "server/server.mjs"]
