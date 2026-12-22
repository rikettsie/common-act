# Caddy with the Infomaniak DNS module, needed for the wildcard certificate
# (*.commonact.fr) through the DNS-01 challenge: the domain's zone is at
# Infomaniak.
FROM caddy:2-builder AS build
RUN xcaddy build --with github.com/caddy-dns/infomaniak

FROM caddy:2
COPY --from=build /usr/bin/caddy /usr/bin/caddy
