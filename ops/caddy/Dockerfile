# Caddy with a DNS module, needed for the wildcard certificate
# (*.<domain>) through the DNS-01 challenge. commonact.fr's zone is at
# Infomaniak; another instance builds with its own provider's module
# (https://github.com/caddy-dns) and adapts the `dns` line of the Caddyfile.
FROM caddy:2-builder AS build
ARG CADDY_DNS_MODULE=github.com/caddy-dns/infomaniak
RUN xcaddy build --with "$CADDY_DNS_MODULE"

FROM caddy:2
COPY --from=build /usr/bin/caddy /usr/bin/caddy
