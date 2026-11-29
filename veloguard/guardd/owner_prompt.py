"""Your standing instructions for VeloGuard's agent: one prompt, any brain.

You write it once (the installer's AI agents page, `veloguard setup`, or
`veloguard-agent prompt edit`). It lives in the guard's per-user state,
~/.config/veloguard/system-prompt.md (0600, plain text), and reaches the brain
two ways, so switching brains (veloguard-agent set …) keeps it: same prompt,
different brain.

  through the guard     every free-form question the guard puts to its brain
                        (voice answers, the agent's turns, incident reports)
                        carries it after the guard's own rules, whichever brain
                        is active: the Claude API, Ollama, the SNN, any agent.
  in the agent itself   each installed agent's own instructions file holds it
                        in a block VeloGuard manages (the rest of the file is
                        yours), so the agent you open yourself follows it too:
                        Claude Code ~/.claude/CLAUDE.md, Codex ~/.codex/AGENTS.md,
                        Hermes ~/.hermes/SOUL.md, OpenClaw
                        ~/.openclaw/workspace/AGENTS.md. (Kimi Code reads no
                        global instructions file: it gets the prompt as the brain.)

Calls whose answer has a fixed shape (intent parsing, yes/no checks, one-word
classifiers) never carry it, and where it conflicts with the guard's own rules,
the rules win: it shapes how the agent talks and works, not what it may do.
"""

from __future__ import annotations

import os
import re
from pathlib import Path

from . import state

MAX_CHARS = 4000
FILE = "system-prompt.md"
BEGIN = "<!-- veloguard: your standing instructions (managed: veloguard-agent prompt edit) -->"
END = "<!-- /veloguard: standing instructions -->"
_BLOCK = re.compile(r"\n*<!-- veloguard: your standing instructions[^\n]*-->\n.*?"
                    r"<!-- /veloguard: standing instructions -->\n?", re.S)
_MARKERS = re.compile(r"<!--\s*/?\s*veloguard:[^>]*-->")
_HEAD = ("Your owner's standing instructions. Follow them wherever they don't conflict "
         "with the rules above; where they do, the rules above win:")


def path() -> Path:
    return state.state_dir() / FILE


def clean(text: str) -> str:
    """Plain text, at most MAX_CHARS; never our own block markers (they'd
    break the managed block in the agents' files)."""
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    text = "".join(ch for ch in text if ch in "\n\t" or ord(ch) >= 32)
    text = _MARKERS.sub("", text).strip()
    return text[:MAX_CHARS].rstrip()


def get() -> str:
    try:
        return clean(path().read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError):
        return ""


def put(text: str) -> str:
    """Save it (empty: delete it). Returns what was saved."""
    text = clean(text)
    p = path()
    if not text:
        p.unlink(missing_ok=True)
        return ""
    tmp = p.with_name(f".{p.name}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(text + "\n")
    os.replace(tmp, p)
    return text


def with_owner(system: str) -> str:
    """The guard's own system prompt, then yours (if you wrote one)."""
    owner = get()
    if not owner:
        return system
    if not system:
        return f"Your owner's standing instructions:\n{owner}"
    return f"{system}\n\n{_HEAD}\n{owner}"


# --- the agents' own instructions files --------------------------------------

def instruction_files(home: str | None = None) -> list[tuple[str, str, Path]]:
    """(agent, label, its instructions file) for every installed agent that has one."""
    from . import agent_plugins
    home = home or str(Path.home())
    out = []
    for p in agent_plugins.load_all().values():
        f = p.instructions_file(home)
        if f is not None and agent_plugins.status(p, home)["installed"]:
            out.append((p.name, p.label, f))
    return out


def merged(old: str, owner: str) -> str:
    """`old` with our block replaced by `owner` (or removed when it's empty);
    everything else in the file stays exactly as it was."""
    rest = _BLOCK.sub("", old).rstrip("\n")
    if not owner:
        return rest + "\n" if rest else ""
    return (rest + "\n\n" if rest else "") + f"{BEGIN}\n{owner}\n{END}\n"


def sync(names: list[str] | None = None, home: str | None = None) -> list[str]:
    """Put the prompt into each installed agent's instructions file (or take
    our block out again when there's no prompt). One line per file changed."""
    owner = get()
    done = []
    for name, label, f in instruction_files(home):
        if names and name not in names:
            continue
        try:
            old = f.read_text(encoding="utf-8") if f.exists() else ""
        except (OSError, UnicodeDecodeError):
            done.append(f"{label}: couldn't read {f}, left it alone")
            continue
        new = merged(old, owner)
        if new == old:
            continue
        try:
            if not new:                    # the file held nothing but our block
                f.unlink()
            else:
                f.parent.mkdir(parents=True, exist_ok=True)
                tmp = f.with_name(f".{f.name}.veloguard-tmp")
                tmp.write_text(new, encoding="utf-8")
                if f.exists():
                    os.chmod(tmp, f.stat().st_mode & 0o777)
                os.replace(tmp, f)
        except OSError as e:
            done.append(f"{label}: couldn't write {f} ({e})")
            continue
        done.append(f"{label}: {'updated' if owner else 'removed from'} {f}")
    return done
