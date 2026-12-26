FROM mcr.microsoft.com/playwright:v1.66.0-noble

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       openbox x11vnc novnc websockify dbus-x11 xdotool mousepad pcmanfm \
    && rm -rf /var/lib/apt/lists/*

RUN useradd --create-home --shell /bin/bash agent \
    && mkdir -p /opt/hello/mocks /opt/hello/bin /opt/hello/openbox /var/log/hello /tmp/.X11-unix \
    && chown -R agent:agent /opt/hello /var/log/hello /tmp/.X11-unix

COPY mocks/ /opt/hello/mocks/
# Bench scenarios live in the image so cluster Jobs need no volume.
# The chown -R agent:agent /opt/hello below makes them readable by agent.
COPY evals/scenarios/ /opt/hello/scenarios/
COPY sandbox/bin/ /opt/hello/bin/
COPY sandbox/entrypoint.sh /usr/local/bin/hello-entrypoint
COPY sandbox/openbox.rc.xml /opt/hello/openbox/rc.xml
COPY sandbox/screenshot.mjs /opt/hello/screenshot.mjs
COPY sandbox/novnc-index.html /usr/share/novnc/index.html

RUN chmod 755 /usr/local/bin/hello-entrypoint \
    && chown -R agent:agent /opt/hello

ENV DISPLAY=:99 \
    HELLO_SANDBOX=1 \
    PATH=/opt/hello/bin:${PATH}

USER agent
WORKDIR /opt/hello
ENTRYPOINT ["/usr/local/bin/hello-entrypoint"]
