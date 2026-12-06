"""Shared plumbing for the iso/test helpers: where boot.sh put its sockets,
and a line-oriented JSON connection to one of them (QMP or the guest agent).
(c) VeloGuardOS — IVELINYTBG1
"""
import json
import os
import socket


def vm_dir() -> str:
    """The same default as boot.sh: $VM_DIR, else $XDG_RUNTIME_DIR/veloguard-vm, else /tmp."""
    return os.environ.get("VM_DIR") or os.path.join(
        os.environ.get("XDG_RUNTIME_DIR") or "/tmp", "veloguard-vm")


class Json:
    """One JSON object per line, both ways (QMP and qemu-ga both speak this)."""

    def __init__(self, name: str, timeout: float = 30):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.settimeout(timeout)
        self.sock.connect(os.path.join(vm_dir(), name))
        self.f = self.sock.makefile("rw")

    def send(self, execute: str, arguments=None) -> None:
        m = {"execute": execute}
        if arguments is not None:
            m["arguments"] = arguments
        self.f.write(json.dumps(m) + "\n")
        self.f.flush()

    def read(self) -> dict:
        line = self.f.readline()
        if not line:
            raise ConnectionError("the VM closed the socket")
        return json.loads(line)

    def reply(self) -> dict:
        """The next answer, skipping QMP's asynchronous events."""
        while True:
            r = self.read()
            if "return" in r or "error" in r:
                return r


def qmp() -> Json:
    c = Json("qmp.sock")
    c.read()                               # the greeting
    c.send("qmp_capabilities")
    c.reply()
    return c
