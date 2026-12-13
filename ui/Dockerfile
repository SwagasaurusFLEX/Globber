# Railway: this service's Root Directory is /ui. One Node server serves the static site and /api/upload
# (coin images + metadata to Arweave through ArDrive Turbo, paid by Globber).
# dist/app.js is built locally (npm run build) and committed, so the image needs no build step.
# Set on Railway: UPLOADER_KEY (the uploader wallet's secret key) and NETWORK (devnet | mainnet). PORT is Railway's.
FROM node:22-alpine
WORKDIR /srv
COPY server/package.json server/package-lock.json server/
RUN cd server && npm ci --omit=dev && npm cache clean --force
COPY index.html style.css ./
COPY dist/app.js dist/app.js
COPY server/server.mjs server/
ENV HOST=0.0.0.0 NODE_ENV=production
USER node
CMD ["node", "server/server.mjs"]
