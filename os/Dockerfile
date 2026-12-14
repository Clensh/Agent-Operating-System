# A reproducible Debian user space for systemd-nspawn. Only the root filesystem
# is exported. There is no Docker dependency in the running machine.
FROM debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
ARG DEBIAN_FRONTEND=noninteractive
RUN apt-get -o Acquire::Retries=3 update && \
    apt-get install -y --no-install-recommends \
      ca-certificates curl gpgv openssl systemd systemd-sysv libpam-systemd dbus-user-session \
      locales tzdata iproute2 procps psmisc iputils-ping less nano file rsync unzip zip xz-utils zstd \
      python3 python3-venv sqlite3 btrfs-progs git git-lfs gh openssh-client ripgrep fd-find jq tmux \
      make gcc g++ pkg-config libc6-dev libssl-dev nodejs npm universal-ctags \
      tigervnc-standalone-server tigervnc-tools novnc websockify dbus-x11 x11-utils x11-xserver-utils \
      xfce4-panel xfce4-session xfce4-settings xfdesktop4 xfwm4 xfce4-terminal thunar mousepad \
      fonts-dejavu-core fonts-liberation papirus-icon-theme adwaita-icon-theme librsvg2-common xdg-utils xauth \
      firefox-esr && \
    rm -rf /var/lib/apt/lists/* && rm -f /usr/sbin/policy-rc.d /etc/machine-id /var/lib/dbus/machine-id && \
    touch /etc/machine-id && ln -s /etc/machine-id /var/lib/dbus/machine-id && \
    useradd --uid 1000 --create-home --shell /bin/bash agent && \
    useradd --system --home-dir /var/lib/agent-os --create-home --shell /usr/sbin/nologin conductor && \
    install -d -o agent -g agent -m 0700 /home/agent/Projects /home/agent/.local /home/agent/.config && \
    install -d -m 0755 /etc/agent-os /opt/agent-os/releases /opt/agent-os/tools && \
    printf 'agent-os\n' > /etc/hostname && \
    printf 'LANG=C.UTF-8\n' > /etc/default/locale && \
    printf 'PRETTY_NAME="Agent OS (Debian 13)"\nNAME="Agent OS"\nID=agentos\nID_LIKE=debian\nVERSION_ID=13\nVERSION_CODENAME=trixie\nHOME_URL=https://github.com/Clensh/Agent-Operating-System\n' > /etc/os-release && \
    systemctl set-default multi-user.target && \
    systemctl mask systemd-networkd.service getty@tty1.service console-getty.service apt-daily.timer apt-daily-upgrade.timer
CMD ["/sbin/init"]
