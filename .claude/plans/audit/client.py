"""A small MCP stdio client for sketch-mcp-server, for scripted audits."""

import json
import subprocess
import time

BINARY = "/home/max/Projects/rust/sketch-mcp-server/target/release/sketch-mcp-server"


class Server:
    def __init__(self, binary=BINARY, env=None):
        self.proc = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, text=True, env=env)
        self.n = 0
        self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                    "clientInfo": {"name": "audit", "version": "0"}})
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def _send(self, msg):
        self.proc.stdin.write(json.dumps(msg) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params):
        self.n += 1
        self._send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        while True:
            msg = json.loads(self.proc.stdout.readline())
            if msg.get("id") == self.n:
                return msg

    def tools(self):
        return self.request("tools/list", {})["result"]["tools"]

    def call(self, tool, **args):
        """Returns (ok, value, info): value is parsed JSON or text; info has time, bytes, images."""
        start = time.perf_counter()
        msg = self.request("tools/call", {"name": tool, "arguments": args})
        elapsed = time.perf_counter() - start
        if "error" in msg:
            return False, msg["error"], {"time": elapsed, "bytes": 0, "images": []}
        res = msg["result"]
        texts = [c["text"] for c in res.get("content", []) if c["type"] == "text"]
        images = [c for c in res.get("content", []) if c["type"] == "image"]
        text = texts[0] if texts else ""
        try:
            value = json.loads(text)
        except ValueError:
            value = text
        info = {"time": elapsed, "bytes": sum(len(t) for t in texts), "images": images, "texts": texts}
        return not res.get("isError"), value, info

    def close(self):
        self.proc.kill()
