"""One synchronous, private Node.js channel per compilation."""

import json
import os
import secrets
import socket
import struct
import subprocess
from pathlib import Path
from time import monotonic

from ..common.errors import VelaError
from .codec import Values, check_sizes, metadata


HEADER = struct.Struct("!II")
WORKER = Path(__file__).with_name("worker.mjs")
TIMEOUT = 30
POLL = 0.05


class NodeBridge:
    def __init__(self, vm, executable):
        if not isinstance(executable, (str, Path)) or not Path(executable).is_absolute():
            raise VelaError(0, "An absolute path to the Node.js executable is required", "E_NODE")
        if os.name == "nt" and Path(executable).suffix.lower() in (".bat", ".cmd"):
            raise VelaError(0, "Node.js must be an executable, not a batch script", "E_NODE")
        self.vm = vm
        self.executable = executable
        self._process = self._channel = None
        self._closed = False
        self._names = {}

    def close(self):
        self._closed = True
        try:
            if self._channel is not None:
                self._channel.close()
                self._channel = None
        finally:
            if self._process is not None:
                # Even completed calls may have installed timers or exit hooks.
                self._process.kill()
                self._process.wait()
                self._process = None

    def _start(self):
        def launch(arg, **options):
            env = {k: v for k, v in os.environ.items() if k not in ("NODE_OPTIONS", "NODE_PATH")}
            self._process = subprocess.Popen(
                [self.executable, WORKER, str(arg)],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                **options,
            )

        # Keep both standard output streams separate from the wire, even
        # when a library writes directly to fd 1 or fd 2.
        if os.name != "nt":
            self._channel, peer = socket.socketpair()
            with peer:
                launch(peer.fileno(), stdin=subprocess.DEVNULL, pass_fds=(peer.fileno(),))
            self._channel.settimeout(POLL)
            return

        # Windows cannot inherit a Python socket via pass_fds. Authenticate
        # the worker over a private stdin pipe before sending any user data.
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(POLL)
            secret = secrets.token_hex(32).encode("ascii")
            launch(listener.getsockname()[1], stdin=subprocess.PIPE)
            with self._process.stdin as pipe:
                pipe.write(secret)
            self._channel, _ = self._poll(listener.accept)
            self._channel.settimeout(POLL)
            self._channel.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            if not secrets.compare_digest(secret, self._read(len(secret))):
                raise ValueError("invalid Node.js worker handshake")

    def _poll(self, operation, *args):
        while monotonic() < self._deadline:
            self.vm.charge(self._at, 0)
            try:
                return operation(*args)
            except TimeoutError:
                if self._process.poll() is not None:
                    raise EOFError("worker exited") from None
        raise VelaError(self._at, f"Node.js timed out after {TIMEOUT} seconds", "E_NODE")

    def _transfer(self, operation, buffer):
        remaining = memoryview(buffer)
        while remaining:
            size = self._poll(operation, remaining)
            if not size:
                raise EOFError("worker closed the connection")
            remaining = remaining[size:]

    def _read(self, size):
        result = bytearray(size)
        self._transfer(self._channel.recv_into, result)
        return result

    def _exchange(self, request, binary):
        data = metadata(self.vm, self._at, request)
        if self._process is None:
            self._start()
        for part in (HEADER.pack(len(data), len(binary)), data, binary):
            self._transfer(self._channel.send, part)
        size, raw = HEADER.unpack(self._read(HEADER.size))
        check_sizes(self.vm, self._at, size, raw)
        self.vm.charge(self._at, 1 + (size + raw) // 64, size + raw)
        reply = json.loads(self._read(size).decode("utf-8"))
        if not isinstance(reply, dict) or type(reply.get("ok")) is not bool:
            raise ValueError("invalid worker response")
        if not reply["ok"]:
            error = VelaError(self._at, str(reply.get("error", "worker error"))[:512], "E_NODE")
            if isinstance(reply.get("stack"), str):
                error.details["javascript_stack"] = reply["stack"][:4096]
            raise error
        if "value" not in reply:
            raise ValueError("missing worker result")
        return reply["value"], self._read(raw)

    def _request(self, request, at, label):
        if self._closed:
            raise VelaError(at, "Node.js bridge is closed", "E_NODE")
        self._at = at
        self._deadline = monotonic() + TIMEOUT
        try:
            self.vm.charge(at)
            values = Values(self.vm, at)
            if request["op"] == "call":
                request["args"] = [values.encode(arg) for arg in request["args"]]
            result, raw = self._exchange(request, values.binary)
            if request["op"] == "call":
                return Values(self.vm, at).decode(result, raw)
            if (raw or type(result) is not list or len(result) != len(request["names"])
                    or not all(type(token) is str for token in result)):
                raise ValueError("invalid Node.js export list")
            return dict(zip(request["names"], result))
        except VelaError as error:
            self.close()
            if error.code == "E_NODE":
                error.args = (f"{label}: {error}",)
            raise
        except (OSError, EOFError, ValueError, RecursionError, OverflowError) as error:
            self.close()
            raise VelaError(at, f"{label}: {error}", "E_NODE") from None

    def link(self, spec, parent, names, at):
        request = {"op": "link", "spec": spec, "parent": parent, "names": names}
        exports = self._request(request, at, f"Node.js import {spec}")
        self._names.update((token, f"{spec} ({name})") for name, token in exports.items())
        return exports

    def call(self, token, args, at):
        label = self._names.get(token, "unknown function")
        return self._request({"op": "call", "id": token, "args": args}, at, f"Node.js call {label}")
