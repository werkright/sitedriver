#!/bin/sh
# Xvfb gives Chrome a screen (headless fails bot checks). Chrome only listens on localhost, socat makes its DevTools
# port reachable from the container network. Chrome restarts when it crashes or is closed.
set -eu
rm -f /tmp/.X99-lock
Xvfb :99 -screen 0 1366x900x24 -nolisten tcp &
socat TCP-LISTEN:9223,fork,reuseaddr TCP:127.0.0.1:9222 &
rm -f /profile/Singleton*
while true; do
  google-chrome-stable --user-data-dir=/profile --remote-debugging-port=9222 --no-first-run --no-default-browser-check \
    --password-store=basic --disable-blink-features=AutomationControlled --disable-dev-shm-usage --disable-breakpad \
    --disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding \
    --no-sandbox --lang=de-DE --window-size=1366,900 ${CHROME_ARGS:-} about:blank || true
  sleep 2
done
