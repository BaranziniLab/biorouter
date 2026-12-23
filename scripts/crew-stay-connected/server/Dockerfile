# One SSH server for the Crew "stays connected" runs (see ../crewsc.py). It holds no key and no
# password: the lab puts throwaway ones in each container when it starts.
#   BASE=debian:13      OpenSSH 10, which penalises a source that keeps failing, with fail2ban
#   BASE=ubuntu:22.04   OpenSSH 8.9, without either
ARG BASE=debian:13
FROM ${BASE}
ARG FAIL2BAN=1
RUN set -eu; export DEBIAN_FRONTEND=noninteractive; \
    apt-get update -qq; \
    apt-get install -y -qq --no-install-recommends openssh-server rsyslog procps iproute2 >/dev/null; \
    if [ "$FAIL2BAN" = 1 ]; then \
      apt-get install -y -qq --no-install-recommends fail2ban nftables python3-systemd >/dev/null; fi; \
    rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_*; mkdir -p /run/sshd
RUN for u in alice:2001 bob:2002 hop:2003; do \
      useradd --uid "${u#*:}" --create-home --shell /bin/bash "${u%:*}"; \
      install -d -m 700 -o "${u%:*}" -g "${u%:*}" "/home/${u%:*}/.ssh"; done
COPY sshd.conf /etc/ssh/sshd_config.d/10-crew-sc.conf
COPY jail.local /tmp/jail.local
RUN if [ -d /etc/fail2ban ]; then mv /tmp/jail.local /etc/fail2ban/jail.local; rm -f /etc/fail2ban/jail.d/*; fi
# One time format in both images, so one reader fits both. A container has no kernel log to read.
RUN sed -i -e "/RSYSLOG_TraditionalFileFormat/d" -e "/imklog/d" -e "/RepeatedMsgReduction/d" /etc/rsyslog.conf
COPY start.sh /crew-sc-start
RUN chmod 755 /crew-sc-start
CMD ["/crew-sc-start"]
