# Merk API (REST) and root committer. Same image, different command.
# Build from the repository root:
#   docker build -f deploy/api.Dockerfile -t merk-api .

FROM node:22-slim AS build
WORKDIR /app
COPY mcp/package.json mcp/package-lock.json mcp/
RUN cd mcp && npm ci
COPY mcp mcp
RUN cd mcp && npm run build && npm prune --omit=dev
COPY api/package.json api/package-lock.json api/
RUN cd api && npm ci
COPY api api
RUN cd api && npm run build && npm prune --omit=dev

FROM node:22-slim
ENV NODE_ENV=production
WORKDIR /app
COPY --from=build /app/mcp/package.json mcp/
COPY --from=build /app/mcp/dist mcp/dist
COPY --from=build /app/mcp/node_modules mcp/node_modules
COPY --from=build /app/api/package.json api/
COPY --from=build /app/api/dist api/dist
COPY --from=build /app/api/node_modules api/node_modules
USER node
WORKDIR /app/api
EXPOSE 8080
CMD ["node", "dist/index.js"]
