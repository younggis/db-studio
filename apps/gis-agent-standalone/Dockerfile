# Multi-stage Dockerfile for standalone GIS AI Agent (@db-studio/gis-agent-standalone)
# Build from repository root:
#   docker build -f apps/gis-agent-standalone/Dockerfile -t db-studio/gis-agent-standalone .

FROM node:22-bookworm-slim AS builder
WORKDIR /app

RUN corepack enable && corepack prepare pnpm@10.33.0 --activate

COPY package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json ./
COPY packages/shared/package.json packages/shared/
COPY packages/gis/package.json packages/gis/
COPY packages/ai/package.json packages/ai/
COPY packages/database/package.json packages/database/
COPY packages/gis-agent/package.json packages/gis-agent/
COPY packages/gis-agent-ui/package.json packages/gis-agent-ui/
COPY apps/gis-agent-standalone/package.json apps/gis-agent-standalone/

RUN pnpm install --frozen-lockfile --filter . --filter @db-studio/gis-agent-standalone...

COPY packages/shared packages/shared
COPY packages/gis packages/gis
COPY packages/ai packages/ai
COPY packages/database packages/database
COPY packages/gis-agent packages/gis-agent
COPY packages/gis-agent-ui packages/gis-agent-ui
COPY apps/gis-agent-standalone apps/gis-agent-standalone

RUN pnpm --filter @db-studio/gis-agent-standalone... --sort run build

FROM node:22-bookworm-slim AS runtime
WORKDIR /app

# Install GDAL/OGR + SpatiaLite + PROJ for full vector & raster spatial analysis
RUN apt-get update \
  && apt-get install -y --no-install-recommends gdal-bin libsqlite3-mod-spatialite proj-data ca-certificates \
  && rm -rf /var/lib/apt/lists/*

ENV NODE_ENV=production
ENV GIS_AGENT_HOST=0.0.0.0
ENV GIS_AGENT_PORT=4173
ENV GIS_AGENT_DATA_DIR=/data

COPY --from=builder /app /app

VOLUME ["/data"]
EXPOSE 4173

CMD ["node", "apps/gis-agent-standalone/dist/server/server.js"]
