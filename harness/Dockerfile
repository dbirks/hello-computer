# Ubuntu 24.04 sandbox image for hello-computer v3 Layer 4 / E2E runs.
# Built by the orchestrator/CI only -- never by workers locally.
# Usage: docker build -f harness/Dockerfile -t hello-computer-e2e .
#        docker run --rm -e HELLO_SANDBOX=1 hello-computer-e2e \
#          python3 harness/run_e2e.py --artifacts test-artifacts
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive \
    HELLO_SANDBOX=1 \
    DISPLAY=:99 \
    GDK_BACKEND=x11 \
    LIBGL_ALWAYS_SOFTWARE=1 \
    WEBKIT_DISABLE_DMABUF_RENDERER=1 \
    WEBKIT_DISABLE_COMPOSITING_MODE=1 \
    CHROME_BIN=/usr/bin/google-chrome-stable

RUN apt-get update && apt-get install -y --no-install-recommends \
        libwebkit2gtk-4.1-dev \
        libgtk-3-dev \
        librsvg2-dev \
        libasound2-dev \
        xvfb \
        openbox \
        xcompmgr \
        xdotool \
        scrot \
        x11-utils \
        curl \
        ca-certificates \
        jq \
        nodejs \
        python3 \
        fonts-dejavu-core \
        dbus-x11 \
    && curl -fsSL https://dl.google.com/linux/linux_signing_key.pub \
        | gpg --dearmor -o /usr/share/keyrings/google-chrome.gpg \
    && echo "deb [arch=amd64 signed-by=/usr/share/keyrings/google-chrome.gpg] \
        http://dl.google.com/linux/chrome/deb/ stable main" \
        > /etc/apt/sources.list.d/google-chrome.list \
    && apt-get update && apt-get install -y --no-install-recommends \
        google-chrome-stable \
    && apt-get clean && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace
COPY harness/ ./harness/
COPY mocks/ ./mocks/

CMD ["bash", "-c", "Xvfb :99 -screen 0 1280x720x24 & sleep 1; \
        openbox & xcompmgr & sleep 1; exec python3 harness/run_e2e.py --artifacts test-artifacts"]