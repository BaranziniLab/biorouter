#!/usr/bin/env python3
"""A scripted SSH agent: agent.py SOCKET UPSTREAM LOG HANG_FILE

It passes everything on to a real ssh-agent (UPSTREAM) that holds the run's throwaway key. While
HANG_FILE exists it never answers a request to sign, which is how an agent that waits for a person's
approval looks from outside. LOG gets one line for each request: the time, and "list" or "sign".
"""

import os
import socket
import struct
import sys
import threading
import time

LIST, SIGN = 11, 13


def read(sock, count):
    data = b""
    while len(data) < count:
        more = sock.recv(count - len(data))
        if not more:
            raise EOFError
        data += more
    return data


def message(sock):
    length = struct.unpack(">I", read(sock, 4))[0]
    return read(sock, length)


def serve(client, upstream, log, hang):
    try:
        with client, socket.socket(socket.AF_UNIX) as real:
            real.connect(upstream)
            while True:
                asked = message(client)
                what = {LIST: "list", SIGN: "sign"}.get(asked[0])
                if what:
                    with open(log, "a") as out:
                        out.write(f"{time.time():.3f} {what}\n")
                if what == "sign" and os.path.exists(hang):
                    client.recv(1)  # until the ssh that asked goes away
                    return
                real.sendall(struct.pack(">I", len(asked)) + asked)
                answer = message(real)
                client.sendall(struct.pack(">I", len(answer)) + answer)
    except (EOFError, OSError):
        pass


def main():
    path, upstream, log, hang = sys.argv[1:5]
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(path)
        os.chmod(path, 0o600)
        listener.listen(16)
        while True:
            client, _ = listener.accept()
            threading.Thread(target=serve, args=(client, upstream, log, hang), daemon=True).start()


if __name__ == "__main__":
    main()
