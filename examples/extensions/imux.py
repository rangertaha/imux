"""A single-file helper for writing imux extensions in Python.

It speaks imux's extension contract (docs/extending.md) directly over the
session's socket: no dependencies, Python 3.8+. Copy it beside your
extension.

    from imux import Kernel

    kernel = Kernel("greeter")

    @kernel.method("command.greet")
    def greet(params, role):
        return "hello " + params["args"]

    kernel.call("command.register", name="greet")
    kernel.run()
"""

import json
import os
import socket
import struct
import sys
import threading

REQUEST = 1
CONTROL = 5
PROTOCOL = 0


def socket_path(session=None):
    """The session's socket: $IMUX inside a pane, else the session's in
    the sockets' folder ($IMUX_DIR, $XDG_RUNTIME_DIR/imux, /tmp/imux-USER)."""
    if session is None and os.environ.get("IMUX"):
        return os.environ["IMUX"]
    folder = os.environ.get("IMUX_DIR")
    if not folder:
        runtime = os.environ.get("XDG_RUNTIME_DIR")
        if runtime:
            folder = os.path.join(runtime, "imux")
        else:
            user = os.environ.get("USER") or os.environ.get("USERNAME") or "user"
            import tempfile
            folder = os.path.join(tempfile.gettempdir(), "imux-" + user)
    name = session or os.environ.get("IMUX_SESSION") or "0"
    return os.path.join(folder, name + ".sock")


def connect(path):
    """A connection to the session at `path`: a Unix socket, or (Windows)
    the loopback port and secret its file holds."""
    if hasattr(socket, "AF_UNIX") and not os.path.isfile(path):
        conn = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        conn.connect(path)
        return conn
    with open(path) as file:
        port, secret = file.read().split()
    conn = socket.create_connection(("127.0.0.1", int(port)))
    conn.sendall((secret + "\n").encode())
    return conn


def send_frame(conn, request):
    payload = json.dumps(request).encode()
    conn.sendall(struct.pack(">BI", REQUEST, len(payload)) + payload)


def read_exact(conn, n):
    data = b""
    while len(data) < n:
        chunk = conn.recv(n - len(data))
        if not chunk:
            raise ConnectionError("the session closed the connection")
        data += chunk
    return data


def read_frame(conn):
    tag, length = struct.unpack(">BI", read_exact(conn, 5))
    return tag, json.loads(read_exact(conn, length))


class ImuxError(Exception):
    """A call that came to an error, or something refused."""


class Kernel:
    """A service in a session's kernel."""

    def __init__(self, name, capabilities=(), session=None, path=None):
        self.path = path or socket_path(session)
        self.conn = connect(self.path)
        send_frame(self.conn, {"Service": {
            "name": name, "token": os.environ.get("IMUX_EXTENSION_TOKEN")}})
        self.file = self.conn.makefile("rb")
        self.lock = threading.Lock()
        self.next = 0
        self.waiting = {}
        self.handlers = {}
        self.methods = {}
        self.pending = []
        welcome = self._read()["welcome"]
        self.service = welcome["service"]
        self.session = welcome["session"]
        self.role = welcome["role"]
        self._send({"hello": {"name": name, "protocol": PROTOCOL,
                              "capabilities": list(capabilities)}})

    def _send(self, message):
        line = (json.dumps(message) + "\n").encode()
        with self.lock:
            self.conn.sendall(line)

    def _read(self):
        line = self.file.readline()
        if not line:
            raise ConnectionError("the session ended")
        return json.loads(line)

    def call(self, method, **params):
        """Calls `method` and waits for its answer; an error raises."""
        self.next += 1
        number = self.next
        self._send({"call": {"id": number, "method": method, "params": params}})
        while True:
            message = self._read()
            reply = message.get("reply")
            if reply is not None and reply["id"] == number:
                result = reply["result"]
                if "Err" in result:
                    raise ImuxError(result["Err"])
                return result["Ok"]
            # A refusal has no id: it is of something sent before without
            # waiting (provide, publish, subscribe), never this call's.
            # Kept with the rest, it is said when they are handled.
            self.pending.append(message)

    def publish(self, topic, data=None):
        """An event for whoever subscribes to `topic`."""
        self._send({"publish": {"topic": topic, "data": data}})

    def on(self, topic, handler):
        """Calls `handler(data)` for each event of `topic` (`pane.*`)."""
        self.handlers[topic] = handler
        self._send({"subscribe": {"topics": [topic]}})

    def method(self, name, role="operator"):
        """A decorator: `handler(params, role)` answers calls of `name`,
        from callers of at least `role` (`viewer` for one that only reads;
        the kernel refuses less); what it returns is the answer, what it
        raises the error."""
        def provide(handler):
            self.methods[name] = handler
            self._send({"provide": {"methods": [name], "roles": {name: role}}})
            return handler
        return provide

    def _handle(self, message):
        if "event" in message:
            event = message["event"]
            for topic, handler in self.handlers.items():
                if topic == "*" or topic == event["topic"] or (
                        topic.endswith(".*") and event["topic"].startswith(topic[:-1])):
                    handler(event["data"])
        elif "call" in message:
            call = message["call"]
            handler = self.methods.get(call["method"])
            try:
                if handler is None:
                    raise ImuxError("no method " + call["method"])
                result = {"Ok": handler(call["params"], call.get("role"))}
            except Exception as err:  # the caller is told, the service goes on
                result = {"Err": str(err)}
            self._send({"reply": {"id": call["id"], "result": result}})
        elif "refused" in message:
            print("imux refused: " + message["refused"]["message"], file=sys.stderr)

    def run(self):
        """Serves events and calls until the session ends."""
        try:
            while True:
                while self.pending:
                    self._handle(self.pending.pop(0))
                self._handle(self._read())
        except ConnectionError:
            pass

    def stream(self, pane=None, name="output", send=False, terminal=None):
        """A connection to a pane's stream: raw bytes each way, held to
        the extension's role when it is one (IMUX_EXTENSION_TOKEN)."""
        conn = connect(self.path)
        request = {"Stream": {"pane": pane, "name": name,
                              "terminal": terminal, "send": send}}
        token = os.environ.get("IMUX_EXTENSION_TOKEN")
        if token:
            request = {"As": {"token": token, "request": request}}
        send_frame(conn, request)
        tag, answer = read_frame(conn)
        if tag != CONTROL or "Err" in answer:
            conn.close()
            raise ImuxError(answer.get("Err", "the session gave no answer"))
        return conn

    def feed_pane(self, name, **where):
        """Opens a feed pane: its number, and a stream to draw into."""
        pane = self.call("pane.open", kind="feed", name=name, **where)["pane"]
        return pane, self.stream(pane, "feed", send=True)
