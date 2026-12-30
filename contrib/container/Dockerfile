# imux in a container: a headless session (its mesh node, its store and
# the rest compiled in), for a server or a cluster. Nothing is built here:
# the release's Linux binary is copied in, linux-amd64/imux or
# linux-arm64/imux in the build's context (release.yml lays them out).
#
#   docker run -d --name imux -v imux-config:/home/imux/.config/imux \
#     -v imux-state:/home/imux/.local/state/imux \
#     -v imux-data:/home/imux/.local/share/imux ghcr.io/rangertaha/imux
#   docker exec -it imux imux attach -t main
#
# The session is `main`; mesh.toml and the rest of the config go in the
# config volume, saved layouts and records in the state one, notes in the
# data one.
FROM debian:trixie-slim
ARG TARGETARCH
RUN apt-get update \
 && apt-get install -y --no-install-recommends bash ca-certificates procps tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --shell /bin/bash imux \
 && mkdir -p /home/imux/.config/imux /home/imux/.local/state/imux \
      /home/imux/.local/share/imux \
 && chown -R imux:imux /home/imux
COPY linux-${TARGETARCH}/imux /usr/local/bin/imux
USER imux
WORKDIR /home/imux
ENV SHELL=/bin/bash TERM=xterm-256color
VOLUME ["/home/imux/.config/imux", "/home/imux/.local/state/imux", "/home/imux/.local/share/imux"]
# tini reaps the panes' programs and passes signals on: docker stop ends
# the session as imux kill would.
ENTRYPOINT ["tini", "--", "imux"]
CMD ["server", "-s", "main"]
