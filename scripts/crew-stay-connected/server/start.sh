#!/bin/sh
# Started again by every "docker restart": host keys, accounts and Crew's folders stay, running
# programs do not, which is what a server reboot does to a workspace.
set -eu
rm -f /run/sshd.pid /run/rsyslogd.pid /run/fail2ban/* 2>/dev/null || true
mkdir -p /run/sshd /run/fail2ban
touch /etc/ssh/sshd_config.d/00-mode.conf /var/log/auth.log
# Ubuntu's rsyslog writes as its own user. A log it could not write would read as "no sign-ins".
if id syslog >/dev/null 2>&1; then chown syslog:adm /var/log/auth.log; fi
# The workspace server is tied to the machine's identity, which an image has none of its own. One for
# each container, kept over a restart.
if [ ! -e /etc/crew-sc-identity ]; then
    tr -d - </proc/sys/kernel/random/uuid >/etc/machine-id
    touch /etc/crew-sc-identity
fi
ssh-keygen -A >/dev/null
rsyslogd
if command -v fail2ban-server >/dev/null; then fail2ban-server -xb start >/dev/null 2>&1 || echo "fail2ban did not start" >&2; fi
exec /usr/sbin/sshd -D
