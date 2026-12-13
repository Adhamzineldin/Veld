# Build:  docker build -t veld-registry registry/
FROM golang:1.26-alpine AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/veld-registry ./cmd/veld-registry

FROM alpine:3.20
RUN adduser -D -u 10001 veld && mkdir /data && chown veld /data
USER veld
WORKDIR /data
COPY --from=build /out/veld-registry /usr/local/bin/veld-registry
ENV VELD_ADDR=:8080 VELD_STORAGE=/data/packages
EXPOSE 8080
# Readiness: the process is up and the database answers. The probe reads the port from
# VELD_ADDR only, so set the listen address with VELD_ADDR. A --addr flag does not change
# the probe, and the container then reports unhealthy.
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
  CMD sh -c 'wget -q -O /dev/null "http://127.0.0.1:${VELD_ADDR##*:}/readyz"'
VOLUME /data
ENTRYPOINT ["veld-registry"]
