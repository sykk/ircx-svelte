# soju (https://soju.im), built from source, for local tests and CI.
FROM golang:1-bookworm AS build
ARG SOJU_VERSION=latest
RUN go install codeberg.org/emersion/soju/cmd/soju@${SOJU_VERSION} \
 && go install codeberg.org/emersion/soju/cmd/sojudb@${SOJU_VERSION} \
 && go install codeberg.org/emersion/soju/cmd/sojuctl@${SOJU_VERSION}

FROM debian:bookworm-slim
COPY --from=build /go/bin/soju /go/bin/sojudb /go/bin/sojuctl /usr/local/bin/
COPY config /etc/soju/config
RUN mkdir -p /var/lib/soju
CMD ["soju", "-config", "/etc/soju/config"]
