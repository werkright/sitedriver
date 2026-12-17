# A headed Chrome on a virtual screen, reachable over CDP inside a container network. sitedriver connects to it
# with SITEDRIVER_CDP_URL=http://<container>:9223. The profile (cookies, cf_clearance, sign ins) lives in /profile.
FROM rust:1-slim-bookworm AS launcher
WORKDIR /src
COPY launcher .
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get upgrade -y \
 && apt-get install -y --no-install-recommends ca-certificates curl gnupg xvfb fonts-liberation fonts-noto-color-emoji fonts-noto-cjk \
 && curl -fsSL https://dl.google.com/linux/linux_signing_key.pub | gpg --dearmor -o /usr/share/keyrings/google.gpg \
 && echo "deb [arch=amd64 signed-by=/usr/share/keyrings/google.gpg] http://dl.google.com/linux/chrome/deb/ stable main" > /etc/apt/sources.list.d/google.list \
 && apt-get update && apt-get install -y --no-install-recommends google-chrome-stable \
 && apt-get purge -y curl gnupg && apt-get autoremove -y && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1000 chrome && mkdir /profile && chown chrome /profile
COPY --from=launcher /src/target/release/chrome-launcher /usr/local/bin/chrome-launcher
USER chrome
ENV DISPLAY=:99 LANG=de_DE.UTF-8
VOLUME /profile
EXPOSE 9223
ENTRYPOINT ["/usr/local/bin/chrome-launcher"]
