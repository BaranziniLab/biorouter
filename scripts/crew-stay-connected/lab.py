"""The server side of a run: containers, accounts, workspaces, and the faults.

Every container, network and folder is named crew-sc-<lab>. Nothing else in Docker is touched, and
the server is only reached with `docker exec`, so the harness never adds a line to the log it judges.
"""

import json
import re
import secrets
import shutil
import socket
import subprocess
import time
from datetime import datetime
from pathlib import Path

from service import Service

HERE = Path(__file__).resolve().parent
IMAGES = {"debian13": ("debian:13", "1"), "ubuntu2204": ("ubuntu:22.04", "0")}
PREFIX = "crew-sc-"
WORKSPACES = ("ws1", "ws2", "ws3")
# Anchored at the start of the command, so that the shell which carries the pattern never matches it.
BROKER, BRIDGE = "^[^ ]*biorouter-crew serve", "^[^ ]*biorouter-crew bridge"
# One sign-in: "sshd-session -D -R" from OpenSSH 9.8 on (behind the emulator's own name), else
# "sshd: user", which the emulator shows as "sshd -D -R". The listener is "sshd -D".
SESSION = "^[^ ]*(rosetta [^ ]*)?sshd-session|^sshd: |sshd -D -R$"
#: What a person puts in their SSH settings so that Crew admits a host (docs/crew/design/ssh-hop-policy.md).
HARDENING = """  IdentitiesOnly yes
  StrictHostKeyChecking yes
  UserKnownHostsFile {known_hosts}
  GlobalKnownHostsFile /dev/null
  ForwardAgent no
  ForwardX11 no
  PermitLocalCommand no
  ClearAllForwardings yes
  ControlMaster no
  ControlPersist no
  ControlPath none
"""


def docker(*args, check=True, stdin=None, timeout=180):
    done = subprocess.run(["docker", *args], input=stdin, capture_output=True, text=True, timeout=timeout)
    if check and done.returncode:
        raise RuntimeError(f"docker {args[0]} failed: {done.stderr.strip()[-600:]}")
    return done.stdout


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def build(image, force=False):
    base, fail2ban = IMAGES[image]
    tag = PREFIX + image
    if not force and docker("images", "-q", tag).strip():
        return
    # The Crew server program is x86_64 Linux, so the servers are too.
    docker("build", "-q", "--platform", "linux/amd64", "-t", tag, "--build-arg", f"BASE={base}",
           "--build-arg", f"FAIL2BAN={fail2ban}", str(HERE / "server"), timeout=1200)


class Lab:
    def __init__(self, name, folder, image="debian13", jump=False):
        self.name, self.image, self.jump = name, image, jump
        self.folder = Path(folder)
        self.net = PREFIX + name
        self.srv = f"{PREFIX}{name}-srv"
        self.hop = f"{PREFIX}{name}-jump"
        self.keys = self.folder / "keys"
        self.ports = {}
        self.password = None

    # ---- up and down -------------------------------------------------------------------------

    def up(self):
        build(self.image)
        self.down()
        self.keys.mkdir(parents=True, mode=0o700)
        docker("network", "create", self.net)
        self._container(self.srv)
        if self.jump:
            self._container(self.hop)
        # The password only exists in these containers. It is kept in the lab's folder for the pty.
        self.password = secrets.token_hex(12)
        (self.keys / "password").write_text(self.password)
        for user in ("alice", "bob", "hop"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", f"crew-sc-{user}",
                            "-f", str(self.keys / user)], check=True)
        for box in filter(None, (self.srv, self.jump and self.hop)):
            docker("exec", "-i", box, "chpasswd",
                   stdin="".join(f"{user}:{self.password}\n" for user in ("alice", "bob", "hop")))
            for user in ("alice", "bob", "hop"):
                docker("exec", "-i", "-u", user, box, "sh", "-c",
                       f"umask 077; cat > /home/{user}/.ssh/authorized_keys",
                       stdin=(self.keys / f"{user}.pub").read_text())
            self.wait_ssh(box)
        return self

    def _container(self, box):
        port = self.ports[box] = free_port()
        docker("run", "-d", "--init", "--platform", "linux/amd64", "--name", box, "--hostname", box,
               "--network", self.net, "--cap-add", "NET_ADMIN", "-p", f"127.0.0.1:{port}:22",
               "--memory", "2g", "--pids-limit", "2000", PREFIX + self.image)

    def down(self):
        for box in (self.srv, self.hop):
            docker("rm", "-f", box, check=False)
        docker("network", "rm", self.net, check=False)
        shutil.rmtree(self.keys, ignore_errors=True)

    def wait_ssh(self, box=None, limit=60):
        """Until the server says its first line, asked from inside the container so that no log
        line and no penalty comes from it... beyond the one connection sshd itself drops."""
        box = box or self.srv
        end = time.time() + limit
        while time.time() < end:
            if docker("exec", box, "sh", "-c", "ss -ltnH 'sport = :22' | head -1", check=False).strip():
                return
            time.sleep(0.2)
        raise RuntimeError(f"{box}: sshd did not listen within {limit} s")

    def reachable(self, box=None, limit=3.0):
        """Whether a program on this computer gets the server's first line now."""
        try:
            with socket.create_connection(("127.0.0.1", self.ports[box or self.srv]), limit) as tried:
                tried.settimeout(limit)
                return tried.recv(4) == b"SSH-"
        except OSError:
            return False

    # ---- the person's computer -----------------------------------------------------------------

    def write_ssh(self, service, user="alice", key=True, agent=None, via_jump=False, extra=""):
        """The profile's SSH settings and known hosts. The target is always called crew-sc-server."""
        known = service.ssh_dir / "known_hosts"
        lines = []
        for box in filter(None, (self.srv, self.jump and self.hop)):
            host_key = docker("exec", box, "cat", "/etc/ssh/ssh_host_ed25519_key.pub").split()
            names = f"[127.0.0.1]:{self.ports[box]},{box}"
            lines.append(f"{names} {host_key[0]} {host_key[1]}\n")
        known.write_text("".join(lines))
        for name in ("alice", "bob", "hop"):
            for suffix in ("", ".pub"):
                target = service.ssh_dir / f"id_{name}{suffix}"
                shutil.copyfile(self.keys / f"{name}{suffix}", target)
                target.chmod(0o600)
        hard = HARDENING.format(known_hosts=known)
        identity = f"  IdentityFile {service.ssh_dir / f'id_{user}'}\n" if key else \
            f"  IdentityFile {service.ssh_dir / 'no-key'}\n"
        if agent:  # the key is only in the agent: ssh finds the public half, and asks the agent to sign
            (service.ssh_dir / f"id_{user}").unlink()
            identity = f"  IdentityFile {service.ssh_dir / f'id_{user}.pub'}\n  IdentityAgent {agent}\n"
        text = ""
        if via_jump:
            text += (f"Host crew-sc-jump\n  HostName 127.0.0.1\n  Port {self.ports[self.hop]}\n  User hop\n"
                     f"  IdentityFile {service.ssh_dir / 'id_hop'}\n{hard}\n"
                     f"Host crew-sc-server\n  HostName {self.srv}\n  Port 22\n  User {user}\n"
                     f"  ProxyJump crew-sc-jump\n{identity}{hard}\n")
        else:
            text += (f"Host crew-sc-server\n  HostName 127.0.0.1\n  Port {self.ports[self.srv]}\n"
                     f"  User {user}\n{identity}{hard}\n")
        config = service.ssh_dir / "config"
        config.write_text(text + extra)
        config.chmod(0o600)

    # ---- workspaces on the server ----------------------------------------------------------------

    def as_user(self, user, script, check=True, timeout=60):
        home = "/root" if user == "root" else f"/home/{user}"
        return docker("exec", "-u", user, "-e", f"HOME={home}", "-w", home, self.srv,
                      "bash", "-c", script, check=check, timeout=timeout)

    def hosted(self):
        """The workspaces alice hosts: name -> {id, running, ...}, as Crew itself lists them."""
        listed = json.loads(self.as_user("alice", "~/.local/bin/biorouter-crew workspaces"))
        return {one["name"]: one for one in listed.get("workspaces", listed.get("hosted", []))}

    def broker_pids(self):
        out = self.as_user("alice", f"pgrep -u alice -f '{BROKER}' || true")
        return [int(pid) for pid in out.split()]

    def signal_brokers(self, sig):
        self.as_user("alice", f"pkill -{sig} -u alice -f '{BROKER}' || true")

    def stop_brokers(self):
        """Stop the workspaces the way `biorouter-crew stop` does, with TERM. That command itself needs
        `pidfd_open`, which an emulated x86_64 container on an Apple computer does not have."""
        self.signal_brokers("TERM")
        end = time.time() + 20
        while self.broker_pids():
            if time.time() > end:
                raise RuntimeError("a workspace server did not stop within 20 s")
            time.sleep(0.2)

    def start_brokers(self, names=WORKSPACES):
        for name in names:
            if self.as_user("alice", f"test -d ~/.local/share/biorouter-crew/{name} && echo yes || true").strip():
                self.as_user("alice", f"~/.local/bin/biorouter-crew start --name {name} >/dev/null")

    def bridges(self, user="alice"):
        """How many bridges the account has open: each one uses a place at the workspace."""
        out = self.as_user(user, f"pgrep -u {user} -f '{BRIDGE}' || true")
        return [int(pid) for pid in out.split()]

    def stopped_bridges(self):
        """How many bridges are stopped at this moment."""
        pids = ",".join(str(pid) for pid in self.bridges())
        return self.as_user("alice", f"ps -o stat= -p '{pids}'").count("T") if pids else 0

    def kill_bridges(self, user="alice"):
        self.as_user(user, f"pkill -KILL -u {user} -f '{BRIDGE}' || true")

    # ---- faults ------------------------------------------------------------------------------------

    def network(self, up, box=None):
        box = box or self.srv
        docker("network", "connect" if up else "disconnect", self.net, box)

    def pause(self, paused):
        docker("pause" if paused else "unpause", self.srv)

    def restart(self, box=None):
        docker("restart", "-t", "3", box or self.srv)
        self.wait_ssh(box)

    def cut_box(self, box=None):
        """End every sign-in at a server, as a changed address does. Its listener stays. Finding none
        to end is no error here (a soak may have none left); the judge asks whether links were lost."""
        docker("exec", box or self.srv, "sh", "-c", f"pkill -KILL -f '{SESSION}' || test $? = 1")

    def login_mode(self, mode, user="alice", box=None):
        """key: as set up. password: this account's key is not taken. silent: sign-in works and then
        nothing answers, like a forced command that waits for an approval."""
        text = {"key": "", "password": f"Match User {user}\n  PubkeyAuthentication no\n",
                "silent": f"Match User {user}\n  ForceCommand sleep 86400\n"}[mode]
        box = box or self.srv
        docker("exec", "-i", box, "sh", "-c",
               "cat > /etc/ssh/sshd_config.d/00-mode.conf && pkill -HUP -o -x sshd", stdin=text)

    def closes(self, on, box=None):
        """Whether sshd closes each new connection before the sign-in, as a server does for a moment
        while it goes down or comes up. Sign-ins that are there stay."""
        docker("exec", "-i", box or self.srv, "sh", "-c", "cat > /etc/hosts.deny", stdin="sshd: ALL\n" if on else "")

    # ---- what the server saw -------------------------------------------------------------------------

    def logins(self, box=None, since=0.0):
        """One record for each connection sshd logged: when, who, how it was accepted, how it ended."""
        return parse_auth_log(docker("exec", box or self.srv, "cat", "/var/log/auth.log"), since)

    def penalties(self, box=None):
        """What OpenSSH 9.8+ held against the source. `deferred` is only counted by the server;
        `active` and `dropped` mean that it refused connections for it."""
        lines = [line for line in docker("exec", box or self.srv, "cat", "/var/log/auth.log").splitlines()
                 if "penal" in line.lower()]
        dropped = sum(1 for line in lines if "drop connection" in line)
        deferred = sum(1 for line in lines if "deferred penalty" in line)
        return {"deferred": deferred, "dropped": dropped, "active": len(lines) - deferred - dropped}

    def bans(self, box=None):
        """(currently banned, ever banned, counted lines) by fail2ban, or None where it does not run."""
        out = docker("exec", box or self.srv, "sh", "-c",
                     "command -v fail2ban-client >/dev/null && fail2ban-client status sshd || true")
        numbers = {key.strip(): int(value) for key, value in
                   re.findall(r"(Currently banned|Total banned|Total failed):\s+(\d+)", out)}
        if not numbers:
            return None
        return numbers["Currently banned"], numbers["Total banned"], numbers["Total failed"]


_LINE = re.compile(r"^(\S+) \S+ (sshd[\w-]*)\[(\d+)\]: (.*)$")


def parse_auth_log(text, since=0.0):
    """Pure, so the tests can feed it: groups sshd's lines by connection."""
    found = {}
    for line in text.splitlines():
        match = _LINE.match(line)
        if not match:
            continue
        try:
            when = datetime.fromisoformat(match[1]).timestamp()
        except ValueError:
            continue
        pid, said = int(match[3]), match[4]
        opened = re.match(r"Connection from \S+ port (\d+)", said)
        if opened:
            found[pid] = {"at": round(when, 3), "port": int(opened[1]), "user": None,
                          "accepted": None, "refused": False, "end": None}
        one = found.get(pid)
        if one is None:
            continue
        accepted = re.match(r"Accepted (\S+) for (\S+) ", said)
        if accepted:
            one.update(accepted=accepted[1], user=accepted[2])
        failed = re.match(r"Failed (\S+) for (?:invalid user )?(\S+) ", said)
        named = re.search(r"(?:authenticating|invalid) user (\S+) ", said)
        if failed or named:
            one["user"] = (failed and failed[2]) or named[1]
        if re.search(r"^(Connection (closed|reset)|Disconnected from|Received disconnect|Timeout)", said):
            one["end"] = re.sub(r"\S*\d+\.\d+\.\d+\.\d+\S*|port \d+", "", said)[:120]
            one["refused"] = one["accepted"] is None and one["user"] is not None
    return sorted((one for one in found.values() if one["at"] >= since), key=lambda one: one["at"])


def make_profile(root, bin_dir, broker_dir=None, extra_env=None):
    return Service(root, bin_dir, broker_dir, extra_env).create()
