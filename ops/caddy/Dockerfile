# Caddy with the OVH DNS module, needed for the wildcard certificate
# (*.commonact.fr) through the DNS-01 challenge.
FROM caddy:2-builder AS build
RUN xcaddy build --with github.com/caddy-dns/ovh

FROM caddy:2
COPY --from=build /usr/bin/caddy /usr/bin/caddy
