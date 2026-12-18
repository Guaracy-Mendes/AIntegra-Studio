# AIntegra Studio: web UI + API in one image.  docker build -t aintegra-studio .
FROM node:22-alpine AS web
WORKDIR /w
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-bookworm AS api
RUN apt-get update && apt-get install -y --no-install-recommends cmake pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY schemas schemas
COPY db db
RUN cargo build --release -p aintegra-api

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* && useradd -r -u 10001 aintegra \
 && mkdir -p /var/lib/aintegra && chown aintegra /var/lib/aintegra
COPY --from=api /src/target/release/aintegra-api /usr/local/bin/aintegra-api
COPY --from=web /w/dist /srv/web
# without AINTEGRA_MASTER_KEY the server keeps a generated key here (mount a volume on /var/lib/aintegra)
ENV AINTEGRA_ADDR=0.0.0.0:8080 AINTEGRA_WEB_DIR=/srv/web AINTEGRA_KEY_FILE=/var/lib/aintegra/master.key
USER aintegra
EXPOSE 8080
HEALTHCHECK CMD ["/usr/local/bin/aintegra-api", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/aintegra-api"]
