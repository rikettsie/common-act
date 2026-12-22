# syntax=docker/dockerfile:1

# --- Build ---
FROM rust:1.94-slim-bookworm AS build
WORKDIR /src
# Queries are checked against the committed .sqlx data, not a live database.
ENV SQLX_OFFLINE=true
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
    && cp target/release/common-act /usr/local/bin/common-act

# --- Runtime ---
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin common-act \
    && mkdir -p /var/lib/common-act/attachments \
    && chown -R common-act /var/lib/common-act
COPY --from=build /usr/local/bin/common-act /usr/local/bin/common-act
USER common-act
ENV BIND_ADDR=0.0.0.0:8080 \
    LOG_FORMAT=json \
    ATTACHMENTS_DIR=/var/lib/common-act/attachments
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD ["common-act", "healthcheck"]
ENTRYPOINT ["common-act"]
CMD ["serve"]
