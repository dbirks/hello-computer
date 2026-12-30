# hello-computer deterministic headless Linux desktop eval sandbox.
#
# Ubuntu 24.04 + Xvfb + Openbox + dbus-run-session + at-spi2-core + Google Chrome
# (with --force-renderer-accessibility) + computer-use-linux v0.7.79 (SHA-256
# verified) + Node mock servers (mocks/) + Python3 + GTK4/PyGObject test support.
#
# NOTE: ubuntu:24.04's `chromium-browser` apt package is a snap stub that FAILS
# inside Docker, so we install google-chrome-stable from Google's .deb instead.

FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive

# --- System packages -------------------------------------------------------
RUN apt-get update && apt-get install -y --no-install-recommends \
        # X11 + window manager + screenshot/input tooling
        xvfb \
        openbox \
        x11-utils \
        xdotool \
        wmctrl \
        x11-xserver-utils \
        scrot \
        imagemagick \
        xterm \
        procps \
        # D-Bus + AT-SPI accessibility stack
        dbus \
        dbus-x11 \
        at-spi2-core \
        libatk-adaptor \
        gir1.2-atspi-2.0 \
        # GTK4 / PyGObject test fixtures
        python3 \
        python3-gi \
        python3-gi-cairo \
        python3-yaml \
        python3-requests \
        gir1.2-gtk-4.0 \
        libgtk-4-1 \
        libgtk-4-dev \
        # Node (Ubuntu 24.04 ships v18.19; mocks/server.mjs only needs node:http + node:test)
        nodejs \
        # Utilities
        curl \
        ca-certificates \
        jq \
        fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*

# --- Google Chrome (snap-free, supports --force-renderer-accessibility) -----
RUN curl -fsSL -o /tmp/google-chrome-stable_current_amd64.deb \
        https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb \
    && apt-get update \
    && apt-get install -y --no-install-recommends /tmp/google-chrome-stable_current_amd64.deb \
    && rm -f /tmp/google-chrome-stable_current_amd64.deb \
    && rm -rf /var/lib/apt/lists/*

# --- computer-use-linux v0.7.79 (SHA-256 verified, per ADR-0003) ------------
ARG CUL_VERSION=v0.7.79
ARG CUL_SHA256_URL=https://github.com/agent-sh/computer-use-linux/releases/download/v0.7.79/computer-use-linux-x86_64-unknown-linux-gnu.sha256
RUN curl -fsSL -o /tmp/computer-use-linux \
        "https://github.com/agent-sh/computer-use-linux/releases/download/${CUL_VERSION}/computer-use-linux-x86_64-unknown-linux-gnu" \
    && curl -fsSL -o /tmp/computer-use-linux.sha256 "${CUL_SHA256_URL}" \
    && expected="$(awk '{print $1}' /tmp/computer-use-linux.sha256)" \
    && actual="$(sha256sum /tmp/computer-use-linux | awk '{print $1}')" \
    && [ "$expected" = "$actual" ] \
    && install -m 0755 /tmp/computer-use-linux /usr/local/bin/computer-use-linux \
    && rm -f /tmp/computer-use-linux /tmp/computer-use-linux.sha256

# --- Sandbox environment ----------------------------------------------------
ENV HELLO_SANDBOX=1 \
    DISPLAY=:99 \
    XDG_SESSION_TYPE=x11 \
    ACCESSIBILITY_ENABLED=1 \
    GTK_A11Y=atspi \
    GTK_MODULES=gail:atk-bridge \
    NO_AT_BRIDGE=0 \
    QT_ACCESSIBILITY=1 \
    GDK_BACKEND=x11 \
    GSK_RENDERER=cairo \
    LIBGL_ALWAYS_SOFTWARE=1 \
    CHROME_BIN=/usr/bin/google-chrome-stable

# --- Deterministic Openbox config ------------------------------------------
RUN mkdir -p /root/.config/openbox && printf '%s\n' \
    '<?xml version="1.0" encoding="UTF-8"?>' \
    '<openbox_config xmlns="http://openbox.org/3.4/rc" xmlns:xi="http://www.w3.org/2001/XInclude">' \
    '  <focus>' \
    '    <focusNew>yes</focusNew>' \
    '    <followMouse>no</followMouse>' \
    '  </focus>' \
    '</openbox_config>' \
    > /root/.config/openbox/rc.xml

# --- App payload -------------------------------------------------------------
WORKDIR /app
COPY mocks/ /app/mocks/
COPY eval/ /app/eval/
RUN chmod +x /app/eval/entrypoint.sh && mkdir -p /app/eval/mock_apps

ENTRYPOINT ["/app/eval/entrypoint.sh"]
