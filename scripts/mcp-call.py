#!/usr/bin/env python3
"""Call one tool of salt's MCP server over stdio, as an MCP client would.

    python3 scripts/mcp-call.py <tool> '<json arguments>'
    python3 scripts/mcp-call.py --list

Starts `salt-lang mcp`, does the MCP handshake, calls the tool and prints the
text it returns. Useful for testing the server, and for agents that cannot load
MCP servers themselves.
"""
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
BINARY = os.environ.get("SALT_BIN", os.path.join(HERE, "..", "target", "release", "salt-lang"))


def main():
    if len(sys.argv) < 2:
        print(__doc__)
        return 64
    server = subprocess.Popen([BINARY, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def send(message):
        server.stdin.write(json.dumps(message) + "\n")
        server.stdin.flush()

    def receive(wanted_id):
        for line in server.stdout:
            line = line.strip()
            if not line:
                continue
            reply = json.loads(line)
            if reply.get("id") == wanted_id:
                return reply
        return None

    send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "mcp-call", "version": "1"}}})
    receive(1)
    send({"jsonrpc": "2.0", "method": "notifications/initialized"})
    if sys.argv[1] == "--list":
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        for tool in receive(2)["result"]["tools"]:
            print(f"{tool['name']}: {tool['description']}\n")
        code = 0
    else:
        arguments = json.loads(sys.argv[2]) if len(sys.argv) > 2 else {}
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": sys.argv[1], "arguments": arguments}})
        reply = receive(2)
        if reply is None:
            print("The server closed without answering.")
            code = 1
        elif "error" in reply:
            print(reply["error"].get("message", reply["error"]))
            code = 1
        else:
            result = reply["result"]
            for item in result.get("content", []):
                if item.get("type") == "text":
                    print(item["text"])
            code = 1 if result.get("isError") else 0
    server.stdin.close()
    try:
        server.wait(timeout=5)
    except subprocess.TimeoutExpired:
        server.kill()
    return code


if __name__ == "__main__":
    sys.exit(main())
