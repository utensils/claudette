# Standalone WebKitGTK 4.1 + Xvfb image for linux/gtkprobe.py. Not the app.
FROM rust:1.99.1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends \
  libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf \
  libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libasound2-dev \
  python3-gi gir1.2-webkit2-4.1 xvfb xauth rsync && rm -rf /var/lib/apt/lists/*
