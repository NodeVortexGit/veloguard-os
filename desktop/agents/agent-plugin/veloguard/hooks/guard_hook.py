#!/usr/bin/env python3
"""Moved to /opt/veloguard/bin/veloguard-hook (rust/src/hook.rs). An agent
configured before that still names this path: hand over — or refuse, never let
a call through unchecked. Gone once veloguard-agent-connect has been round."""
import json
import os
import sys

try:
    os.execv("/opt/veloguard/bin/veloguard-hook", ["veloguard-hook", *sys.argv[1:]])
except OSError as e:
    why = f"VeloGuard couldn't check this call ({e}), so it doesn't run."
    print(json.dumps({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny",
                                             "permissionDecisionReason": why}, "decision": "block", "reason": why}))
