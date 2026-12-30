"""VeloGuard's guard for Hermes Agent (native plugin: pre_tool_call).

Hermes runs portable Agent Plugins without their hooks, so the portable
"veloguard" plugin brings the guard's MCP tools and skill, and this one brings
the check: before `terminal`, `execute_code`, `write_file` and `patch` run, the
call goes to veloguard-hook — the same root-owned program every other agent's
hook runs (rust/src/hook.rs). Anything it restricts is put to the person as a
desktop Approve/Deny pop-up: approved → it runs; denied or unanswered →
blocked, and the model is told that's the answer. If the program can't be
asked, those tools are blocked: no check, no command.

(Python because Hermes loads its plugins as Python modules.)
"""
from __future__ import annotations

import json
import subprocess
from typing import Any, Optional

HOOK = "/opt/veloguard/bin/veloguard-hook"
SHELL = {"terminal": "command", "execute_code": "code"}
WRITE = {"write_file": ("content",), "patch": ("new_string", "patch")}


def _on_pre_tool_call(tool_name: str = "", args: Any = None, **_: Any) -> Optional[dict]:
    if tool_name not in SHELL and tool_name not in WRITE:
        return None
    args = args if isinstance(args, dict) else {}
    if tool_name in SHELL:
        event = {"tool_name": "terminal", "tool_input": {"command": str(args.get(SHELL[tool_name]) or "")}}
    else:
        event = {"tool_name": "write_file", "tool_input": {
            "path": str(args.get("path") or ""),
            "content": " ".join(str(args.get(t) or "") for t in WRITE[tool_name])}}
    try:
        r = subprocess.run([HOOK, "Hermes"], input=json.dumps(event), capture_output=True, text=True, timeout=110)
        if r.returncode != 0:
            raise OSError(f"exit {r.returncode}")
        out = r.stdout.strip()
        if not out:
            return None                       # nothing against it, or the person approved it
        return {"action": "block", "message": json.loads(out)["reason"]}
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as e:
        return {"action": "block", "message": f"VeloGuard couldn't check this call ({e}), so it doesn't run."}


def register(ctx) -> None:
    ctx.register_hook("pre_tool_call", _on_pre_tool_call)
