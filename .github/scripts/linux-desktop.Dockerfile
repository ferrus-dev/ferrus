# What build-linux-desktop.sh builds and tries the desktop application with.
FROM ubuntu:22.04
RUN apt-get update \
  && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential ca-certificates desktop-file-utils libfontconfig-dev libfreetype-dev \
    libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev mesa-vulkan-drivers \
    pkg-config x11-utils xvfb \
  && rm -rf /var/lib/apt/lists/*
