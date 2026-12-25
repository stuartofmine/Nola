# syntax=docker/dockerfile:1
FROM golang:1.27-alpine AS builder
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY auth.go blobs.go ./
COPY cmd/nola-relay-auth ./cmd/nola-relay-auth
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath -ldflags="-s -w" -o /out/nola-relay-auth ./cmd/nola-relay-auth

FROM alpine:3.21
RUN adduser -D -u 10001 nola && mkdir -p /var/lib/nola-blobs && chown nola:nola /var/lib/nola-blobs
COPY --from=builder /out/nola-relay-auth /usr/local/bin/nola-relay-auth
USER nola
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/nola-relay-auth"]
