FROM --platform=$BUILDPLATFORM node:24-bookworm-slim@sha256:f3690d9da7fcdea20facb2f14f08cbd0f6e442164d8b4bae44f11e850597b48f AS dashboard
WORKDIR /src/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run check && npm test && npm run build

FROM --platform=$BUILDPLATFORM rust:1.99-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY migrations/ migrations/
COPY frontend/src/locales/ frontend/src/locales/
COPY --from=dashboard /src/frontend/dist frontend/dist
COPY docker/build-server.sh /usr/local/src/build-server.sh
ARG TARGETARCH
RUN sh /usr/local/src/build-server.sh "$TARGETARCH"

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 rmail && useradd --uid 10001 --gid rmail --no-create-home rmail \
    && install -d -m 0700 -o rmail -g rmail /var/lib/rmail/data
COPY --from=server /tmp/mailserver /usr/local/bin/mailserver
WORKDIR /var/lib/rmail
USER 10001:10001
VOLUME ["/var/lib/rmail/data"]
EXPOSE 8443 2525 1587 1465 1143 1993
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s \
    CMD status=$(curl --noproxy '*' --silent --insecure --max-time 4 --output /dev/null --write-out '%{http_code}' https://127.0.0.1:8443/api/health) && test "$status" = 200
ENTRYPOINT ["/usr/local/bin/mailserver"]
CMD ["run","--remote-dashboard","--local-tls","--https-listen","0.0.0.0:8443","--smtp-listen","0.0.0.0:2525","--submission-listen","0.0.0.0:1587","--submissions-listen","0.0.0.0:1465","--imap-listen","0.0.0.0:1143","--imaps-listen","0.0.0.0:1993"]
