"""Voice assistant — "Hey Guard" → Voice ID → listen → the brain answers → the pop-up.

USERSPACE, per person (systemd --user: veloguard-voice.service). Everything runs
locally on the CPU; nothing leaves the machine but the question itself, to
whichever brain you use.

  wake      sherpa-onnx keyword spotter (streaming zipformer, 3.3 M params,
            int8, one thread): open vocabulary — the wake phrase is yours to
            change (`veloguard setup`, pref `wake_word`), no training.
  voice ID  sherpa-onnx speaker embedding (CAM++, VoxCeleb). Enrolled
            (`veloguard-voice enroll`, Voice Match-style: say the phrase a few
            times), only your voice wakes it; anyone else's "hey guard" is
            ignored, silently. Not enrolled: any voice wakes it.
  listen    silero VAD ends the question; faster-whisper writes it down.
  answer    the active brain — any of them, with your standing instructions
            (owner_prompt.py: the same prompt whichever brain) — shown in the
            pop-up and spoken with Piper when the context allows (should_speak).
  pop-up    every desktop's pop-up (Quickshell; GNOME: the VeloGuard extension)
            subscribes to $XDG_RUNTIME_DIR/veloguard/voice.sock: JSON lines out
            (state, level, heard, answer, enroll), commands in (listen, enroll,
            cancel, close, forget, status). `veloguard-voice stream` is that
            subscriber.

CPU: while waiting for the wake phrase only the keyword spotter runs (a few
percent of one core); the VAD and Whisper run only after it fires.
"""

from __future__ import annotations

import collections
import json
import os
import queue
import re
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timezone
from pathlib import Path

from . import memory, owner_prompt, state
from .ai_adapter import get_adapter

SR = 16000
CHUNK = SR // 10                         # 100 ms of audio per step
DEFAULT_WAKE = "hey guard"
_wake_fallback: str | None = None        # set when the chosen phrase can't be spotted
WAKE_WORD = lambda: _wake_fallback or memory.get_pref("wake_word", DEFAULT_WAKE)
CONTEXT = lambda: memory.get_pref("voice_context", "")  # e.g. "someone is sleeping"

VOICE_SYSTEM = ("You are VeloGuard, the guard of this computer, answering out loud in a "
                "small pop-up. A first line starting “Right now:” is what the guard sees on "
                "this computer at this moment; use it when the question is about this "
                "machine. Answer in one to three short sentences of plain text: no "
                "markdown, no lists, no code blocks.")

ENROLL_STEPS = 5                         # like Voice Match: a handful of samples
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / "veloguard"
SOCKET = RUNTIME / "voice.sock"
DATA = Path(os.environ.get("XDG_DATA_HOME", str(Path.home() / ".local/share"))) / "veloguard"
VOICEPRINT = DATA / "voiceprint.json"


def models_dir() -> Path:
    """Where install-voice.sh put the models (root-owned, read-only)."""
    for d in (os.environ.get("VELOGUARD_VOICE_MODELS"), "/opt/veloguard/voice-models",
              str(DATA / "voice-models")):
        if d and Path(d, "kws").is_dir():
            return Path(d)
    return Path("/opt/veloguard/voice-models")


# --- the context-aware decision -------------------------------------------

def should_speak(context: str, adapter) -> bool:
    """Ask the AI whether to speak ALOUD given the situation. Empty context =>
    yes. The model resolves nuance (earbuds override 'someone sleeping', etc.)."""
    if not context:
        return True
    try:
        ans = adapter.complete(
            "You decide whether a voice assistant should speak ALOUD right now. "
            "Consider the situation carefully (e.g. earbuds override 'someone is "
            "sleeping'). Answer with only YES or NO.",
            f"Situation: {context}\nSpeak aloud?", 8).strip().upper()
        return ans.startswith("Y")
    except Exception:
        return True            # fail open: better to answer than go silent on error


_TTS_FIELD = re.compile(r"\{(text|wav)\}")
TTS_TIMEOUT = 120          # s: a TTS that never finishes doesn't hold up the assistant


def tts_command(template: str, text: str, wav: str | None) -> tuple[list[str], str | None]:
    """(argv, stdin) for one answer from VELOGUARD_TTS_CMD. Split the way a
    shell would split it, but no shell ever runs it: {text} and {wav} fill
    in whole arguments (or parts of one, `--text={text}`) in a single pass,
    so nothing in an answer can become a command or another placeholder.
    Without {text}, the text goes on stdin. ValueError: nothing to run."""
    argv = shlex.split(template)
    if not argv:
        raise ValueError("VELOGUARD_TTS_CMD is empty")
    vals = {"text": text, "wav": wav or ""}
    return ([_TTS_FIELD.sub(lambda m: vals[m.group(1)], a) for a in argv],
            None if "{text}" in template else text)


def _speak_cmd(text: str, started=None) -> None:
    """VELOGUARD_TTS=cmd: any local TTS. With {wav} in the template it writes
    the sound and the player here plays it; without, it speaks by itself.
    Either way `started` gets whatever is making the sound, so ✕ stops it.
    Misconfigured (empty, won't split, not installed): silent, like a
    missing Piper voice."""
    template = os.environ.get("VELOGUARD_TTS_CMD", "")
    with tempfile.TemporaryDirectory() as d:
        wav = os.path.join(d, "answer.wav") if "{wav}" in template else None
        try:
            argv, stdin = tts_command(template, text, wav)
            p = subprocess.Popen(argv, stdin=subprocess.PIPE if stdin is not None else subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL)
        except (ValueError, OSError):
            return
        if wav is None and started:
            started(p)
        try:
            p.communicate(stdin.encode() if stdin is not None else None, timeout=TTS_TIMEOUT)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()
            return
        player = shutil.which("paplay") or shutil.which("aplay")
        if wav is None or p.returncode != 0 or not os.path.exists(wav) or not player:
            return
        q = subprocess.Popen([player, wav])
        if started:
            started(q)
        q.wait()


def speak(text: str, started=None) -> None:
    """Say it: Piper by default; VELOGUARD_TTS=indextts2, or =cmd for any
    local TTS (VELOGUARD_TTS_CMD, see _speak_cmd). started(proc) gets the
    process making the sound as soon as it runs — the pop-up's ✕ stops the
    voice mid-sentence through it."""
    engine = os.environ.get("VELOGUARD_TTS", "piper")
    if engine == "cmd":
        _speak_cmd(text, started)
        return
    if engine == "indextts2":
        p = subprocess.Popen(["indextts2", "--text", text])
        if started:
            started(p)
        p.wait()
        return
    voice = os.environ.get("VELOGUARD_PIPER_VOICE") or str(models_dir() / "piper" / "voice.onnx")
    player = shutil.which("paplay") or shutil.which("aplay")
    if not (Path(voice).exists() and player):
        return
    try:
        import wave
        from piper import PiperVoice
    except ImportError:
        return
    with tempfile.NamedTemporaryFile(suffix=".wav") as w:
        with wave.open(w.name, "wb") as wf:
            PiperVoice.load(voice).synthesize_wav(text, wf)
        p = subprocess.Popen([player, w.name])
        if started:
            started(p)
        p.wait()


# --- the pop-up's line: one socket, JSON lines both ways --------------------

class Bus:
    """Broadcasts events to every pop-up and takes their commands. A slow or
    dead subscriber is dropped — it never stalls the microphone loop."""

    def __init__(self, path: Path = SOCKET):
        self.path = path
        self.clients: list[socket.socket] = []
        self.lock = threading.Lock()
        self.commands: queue.Queue = queue.Queue()
        self.snapshot: dict = {}            # sent to every new subscriber
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        try:
            path.unlink()
        except FileNotFoundError:
            pass
        self.srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.srv.bind(str(path))
        os.chmod(path, 0o600)
        self.srv.listen(8)
        threading.Thread(target=self._accept, daemon=True).start()

    def _accept(self) -> None:
        while True:
            try:
                c, _ = self.srv.accept()
            except OSError:
                return
            c.settimeout(0.2)
            with self.lock:
                self.clients.append(c)
                for ev in self.snapshot.values():
                    self._send(c, {**ev, "replay": True})
            threading.Thread(target=self._read, args=(c,), daemon=True).start()

    def _read(self, c: socket.socket) -> None:
        buf = b""
        while True:
            try:
                d = c.recv(4096)
            except socket.timeout:
                continue
            except OSError:
                break
            if not d:
                break
            buf += d
            while b"\n" in buf:
                line, buf = buf.split(b"\n", 1)
                cmd = line.decode("utf-8", "replace").strip()
                if cmd.startswith("{"):
                    try:
                        cmd = str(json.loads(cmd).get("cmd", ""))
                    except ValueError:
                        cmd = ""
                if cmd in ("listen", "enroll", "cancel", "close", "forget", "status"):
                    self.commands.put(cmd)
        self._drop(c)

    def _send(self, c: socket.socket, ev: dict) -> bool:
        try:
            c.sendall((json.dumps(ev, ensure_ascii=False) + "\n").encode())
            return True
        except OSError:
            return False

    def _drop(self, c: socket.socket) -> None:
        with self.lock:
            if c in self.clients:
                self.clients.remove(c)
        try:
            c.close()
        except OSError:
            pass

    def emit(self, type_: str, **kw) -> None:
        ev = {"type": type_, **kw}
        if type_ in ("config", "state"):
            self.snapshot[type_] = ev
        with self.lock:
            dead = [c for c in self.clients if not self._send(c, ev)]
        for c in dead:
            self._drop(c)

    def close(self) -> None:
        try:
            self.srv.close()
            self.path.unlink()
        except OSError:
            pass


class TermBus:
    """The same events, printed — `guardd voice` in a terminal, and the tests."""
    def __init__(self):
        self.commands: queue.Queue = queue.Queue()

    def emit(self, type_: str, **kw) -> None:
        if type_ == "level":
            return
        print(json.dumps({"type": type_, **kw}, ensure_ascii=False), flush=True)

    def close(self) -> None:
        pass


# --- the microphone (or test WAVs) -----------------------------------------

class Mic:
    """16 kHz mono float32 chunks from PipeWire/PulseAudio (parecord), ALSA
    (arecord) — or WAV files for tests (`inputs`), fed in real time unless
    fast=True. Raw PCM through a subprocess: no PortAudio in the loop."""

    def __init__(self, inputs: list[str] | None = None, fast: bool = False):
        self.inputs, self.fast, self.proc = inputs, fast, None
        if not inputs:
            for argv in (["parecord", "--raw", "--format=s16le", f"--rate={SR}", "--channels=1",
                          "--latency-msec=100", "--client-name=VeloGuard voice"],
                         ["arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", str(SR), "-c", "1"]):
                if shutil.which(argv[0]):
                    self.proc = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
                    break
            if self.proc is None:
                raise RuntimeError("no microphone recorder (parecord or arecord)")

    def chunks(self):
        import numpy as np
        if self.inputs:
            import soundfile as sf
            for f in self.inputs:
                a, sr = sf.read(f, dtype="float32", always_2d=True)
                a = a.mean(axis=1)
                if sr != SR:
                    raise ValueError(f"{f}: {sr} Hz, need {SR}")
                for i in range(0, len(a), CHUNK):
                    c = a[i:i + CHUNK]
                    yield np.pad(c, (0, CHUNK - len(c)))
                    if not self.fast:
                        time.sleep(CHUNK / SR)
            return
        need = CHUNK * 2
        while True:
            b = self.proc.stdout.read(need)
            if not b or len(b) < need:
                return
            yield np.frombuffer(b, dtype="<i2").astype("float32") / 32768.0

    def close(self) -> None:
        if self.proc:
            self.proc.terminate()


# --- the engines ------------------------------------------------------------

_PHRASE_RE = re.compile(r"^[A-Za-z][A-Za-z' ]{1,40}$")


class WakePhraseError(ValueError):
    """The wake phrase is one the spotter can't listen for — and only that:
    any other trouble loading the engines isn't the phrase's fault."""


def wake_tokens(phrase: str, kws_dir: Path) -> list[str]:
    """The wake phrase as the spotter's BPE tokens (no pinyin dependency)."""
    if not _PHRASE_RE.match(phrase.strip()):
        raise WakePhraseError(f"wake phrase {phrase!r}: letters and spaces only")
    import sentencepiece as spm
    vocab = {l.split()[0] for l in (kws_dir / "tokens.txt").read_text().splitlines() if l.strip()}
    toks = spm.SentencePieceProcessor(model_file=str(kws_dir / "bpe.model")).encode(
        phrase.strip().upper(), out_type=str)
    missing = [t for t in toks if t not in vocab]
    if missing:
        raise WakePhraseError(f"wake phrase {phrase!r}: the spotter can't spell {missing}")
    return toks


class Engines:
    def __init__(self, models: Path, phrase: str, threads: int = 1):
        import sherpa_onnx
        self.so = sherpa_onnx
        kws = next(models.joinpath("kws").glob("sherpa-onnx-kws-*"))
        RUNTIME.mkdir(parents=True, exist_ok=True, mode=0o700)
        self.keywords = RUNTIME / "keywords.txt"
        self.keywords.write_text(" ".join(wake_tokens(phrase, kws)) + " @WAKE\n")
        enc = lambda part: str(next(kws.glob(f"{part}-*.int8.onnx")))   # noqa: E731
        self.kws = sherpa_onnx.KeywordSpotter(
            tokens=str(kws / "tokens.txt"), encoder=enc("encoder"), decoder=enc("decoder"),
            joiner=enc("joiner"), num_threads=threads, keywords_file=str(self.keywords),
            keywords_score=1.0, keywords_threshold=float(os.environ.get("VELOGUARD_WAKE_THRESHOLD", "0.25")),
            max_active_paths=4, num_trailing_blanks=1, provider="cpu")
        self.spk = sherpa_onnx.SpeakerEmbeddingExtractor(sherpa_onnx.SpeakerEmbeddingExtractorConfig(
            model=str(models / "spk" / "campplus.onnx"), num_threads=threads))
        cfg = sherpa_onnx.VadModelConfig()
        cfg.silero_vad.model = str(models / "vad" / "silero_vad.onnx")
        cfg.silero_vad.threshold = 0.5
        cfg.silero_vad.min_silence_duration = 0.25
        cfg.silero_vad.min_speech_duration = 0.15
        cfg.sample_rate = SR
        cfg.num_threads = threads
        self.vad = sherpa_onnx.VoiceActivityDetector(cfg, buffer_size_in_seconds=20)
        self.whisper = None

    # Two spotter streams, the second shifted half a model chunk (0.32 s):
    # whether the phrase is caught depends on where it falls on the chunk grid,
    # and the two grids catch each other's misses (85% → 93% of wake phrases in
    # the tests, no extra false wakes). Started fresh when speech starts — a
    # phrase near the start of a stream is the spotter's best case.
    def wake_streams(self, preroll):
        import numpy as np
        a, b = self.kws.create_stream(), self.kws.create_stream()
        b.accept_waveform(SR, np.zeros(int(0.32 * SR), np.float32))
        for st in (a, b):
            st.accept_waveform(SR, preroll)
        return [a, b]

    def heard_wake(self, streams, chunk=None) -> bool:
        for st in streams:
            if chunk is not None:
                st.accept_waveform(SR, chunk)
            while self.kws.is_ready(st):
                self.kws.decode_stream(st)
                if self.kws.get_result(st):
                    return True
        return False

    def says_wake(self, audio) -> bool:
        """Does this recording contain the wake phrase? (enrollment check)"""
        import numpy as np
        s = self.kws.create_stream()
        s.accept_waveform(SR, audio)
        s.accept_waveform(SR, np.zeros(int(0.66 * SR), np.float32))
        s.input_finished()
        while self.kws.is_ready(s):
            self.kws.decode_stream(s)
            if self.kws.get_result(s):
                return True
        return False

    def embedding(self, audio):
        import numpy as np
        s = self.spk.create_stream()
        s.accept_waveform(SR, audio)
        s.input_finished()
        e = np.array(self.spk.compute(s), dtype=np.float32)
        return e / (np.linalg.norm(e) or 1.0)

    def transcribe(self, audio) -> str:
        if self.whisper is None:
            from faster_whisper import WhisperModel
            name = os.environ.get("VELOGUARD_STT_MODEL", "base.en")
            local = models_dir() / "whisper" / name
            self.whisper = WhisperModel(str(local) if local.is_dir() else name,
                                        device="cpu", compute_type="int8", cpu_threads=2)
        segs, _ = self.whisper.transcribe(audio, language="en", beam_size=1, vad_filter=False)
        return " ".join(s.text.strip() for s in segs).strip()


def speech_part(audio, frame: int = 320):
    """The voiced stretch of a recording (energy over the noise floor) — what
    the speaker embedding should see, without the silence around it."""
    import numpy as np
    n = len(audio) // frame
    if n < 3:
        return audio
    rms = np.sqrt((audio[:n * frame].reshape(n, frame) ** 2).mean(axis=1) + 1e-12)
    floor = np.percentile(rms, 20)
    on = np.where(rms > max(0.01, floor * 4))[0]
    if len(on) == 0:
        return audio
    return audio[max(0, on[0] - 2) * frame:min(n, on[-1] + 3) * frame]


# --- Voice ID ---------------------------------------------------------------

class VoiceID:
    """Your voiceprint: the mean of your enrollment samples' embeddings, and a
    threshold calibrated on them (how alike YOUR samples are to it, minus a
    margin, within sane bounds). Stored only here, readable only by you."""

    MODEL = "campplus-voxceleb-16k"

    def __init__(self, path: Path = VOICEPRINT):
        self.path = path
        self.print = None
        self.threshold = 0.5
        try:
            d = json.loads(path.read_text())
            if d.get("model") == self.MODEL:
                import numpy as np
                self.print = np.array(d["embedding"], dtype=np.float32)
                self.threshold = float(d["threshold"])
        except (OSError, ValueError, KeyError):
            pass

    @property
    def enrolled(self) -> bool:
        return self.print is not None

    def score(self, emb) -> float:
        return float(emb @ self.print) if self.enrolled else 1.0

    def accepts(self, emb) -> tuple[bool, float]:
        s = self.score(emb)
        return (not self.enrolled) or s >= self.threshold, s

    @staticmethod
    def calibrate(embs) -> tuple:
        import numpy as np
        E = np.array(embs)
        proto = E.mean(axis=0)
        proto /= np.linalg.norm(proto) or 1.0
        sims = E @ proto
        threshold = float(min(0.62, max(0.42, sims.mean() - 0.3)))
        return proto, threshold, [round(float(x), 3) for x in sims]

    def save(self, embs) -> float:
        proto, threshold, sims = self.calibrate(embs)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            json.dump({"model": self.MODEL, "embedding": [round(float(x), 6) for x in proto],
                       "threshold": threshold, "samples": len(embs), "sample_scores": sims,
                       "enrolled": datetime.now(timezone.utc).isoformat(timespec="seconds")}, f)
        os.replace(tmp, self.path)
        self.print, self.threshold = proto, threshold
        return threshold

    def forget(self) -> None:
        try:
            self.path.unlink()
        except FileNotFoundError:
            pass
        self.print = None


# --- what the guard sees, for the answer ------------------------------------

def situation() -> str:
    """A line of facts for the brain — so "is this network safe?" is answered
    about this network, not networks in general. Best effort, a few ms."""
    facts = []
    try:
        out = subprocess.run(["/opt/veloguard/bin/veloguard-netid", "--json"], capture_output=True,
                             text=True, timeout=3).stdout
        net = json.loads(out) if out.strip() else {}
    except (OSError, subprocess.SubprocessError, ValueError):
        net = {}
    if net.get("kind") in ("wifi", "wired"):
        try:
            with open("/var/lib/veloguard/trusted-ssids", encoding="utf-8") as fh:
                trusted = net.get("key", "") in fh.read().split("\n")
        except OSError:
            trusted = False
        sec = net.get("security") or "unknown"
        what = (f"Wi-Fi “{net.get('label', '')}” (security: {sec})" if net["kind"] == "wifi"
                else f"a wired network “{net.get('label', '')}”")
        facts.append(f"on {what}, {'trusted by the owner' if trusted else 'not marked trusted'}")
    elif net.get("kind") == "none":
        facts.append("offline")
    if shutil.which("veloguard-vpn"):
        try:
            up = subprocess.run(["veloguard-vpn", "active"], capture_output=True, timeout=3).returncode == 0
            facts.append(f"VPN {'on' if up else 'off'}")
        except (OSError, subprocess.SubprocessError):
            pass
    return "; ".join(facts)


def session_locked() -> bool:
    """Is this person's graphical session locked? (logind's LockedHint — set by
    the lock screens that report it; best effort.)"""
    try:
        sid = subprocess.run(["loginctl", "show-user", str(os.getuid()), "-p", "Display", "--value"],
                             capture_output=True, text=True, timeout=2).stdout.strip()
        if not sid:
            return False
        return subprocess.run(["loginctl", "show-session", sid, "-p", "LockedHint", "--value"],
                              capture_output=True, text=True, timeout=2).stdout.strip() == "yes"
    except (OSError, subprocess.SubprocessError):
        return False


# --- the assistant ----------------------------------------------------------

def brain_label(provider: str) -> str:
    if state.is_agent(provider):
        from . import agent_plugins
        p = agent_plugins.get(provider)
        return p.label if p else provider
    return {"claude": "Claude (API)", "ollama": "Ollama (local)", "snn": "VeloGuard SNN",
            "mock": "no brain"}.get(provider, provider)


class Assistant:
    LISTEN_WAIT = 6.0        # s to start talking after the wake phrase
    END_SILENCE = 0.8        # s of quiet that ends a question
    MAX_QUESTION = 14.0

    def __init__(self, bus, engines: Engines, voiceid: VoiceID, mic: Mic, answer: bool = True):
        self.bus, self.e, self.vid, self.mic, self.answer = bus, engines, voiceid, mic, answer
        self.ring = collections.deque(maxlen=25)          # the last 2.5 s
        self.busy = threading.Event()
        self.turn = 0                   # bumped by every question and every ✕
        self.player = None              # Piper's player while it speaks

    # the loop: one chunk at a time, nothing blocks it for long
    def run(self) -> None:
        self._config()
        self.bus.emit("state", state="idle")
        cap = None                     # a capture in progress: dict
        spot, after = None, 0.0        # wake streams while someone speaks
        for chunk in self.mic.chunks():
            self.ring.append(chunk)
            while not self.bus.commands.empty():
                cap = self._command(self.bus.commands.get(), cap)
            if cap is not None:
                cap = self._capture(cap, chunk)
                if cap is None:
                    self.e.vad.reset()
                    spot = None
                continue
            # In silence only the VAD runs; the spotter wakes with speech.
            self.e.vad.accept_waveform(chunk)
            speech = self.e.vad.is_speech_detected()
            while not self.e.vad.empty():
                self.e.vad.pop()
            if spot is None:
                if not speech:
                    continue
                spot, after = self.e.wake_streams(np_concat(list(self.ring)[-6:])), 0.0
                woke = self.e.heard_wake(spot)
            else:
                woke = self.e.heard_wake(spot, chunk)
            after = 0.0 if speech else after + CHUNK / SR
            if woke:
                spot = None
                cap = self._woken()
            elif after >= 1.0:         # a second past the speech: nothing said
                spot = None
        # end of input (tests): let a pending answer finish
        while self.busy.is_set():
            time.sleep(0.05)

    def _config(self) -> None:
        provider = state.active_provider(config_default="mock")
        self.bus.emit("config", wake=WAKE_WORD(), voiceid=self.vid.enrolled,
                      brain=brain_label(provider), steps=ENROLL_STEPS)

    def _command(self, cmd: str, cap):
        if cmd == "listen" and cap is None and not self.busy.is_set():
            return self._start_listening(np_concat(list(self.ring)[-3:]))
        if cmd == "enroll" and not self.busy.is_set():
            self.enroll_embs = []
            return self._start_enroll_step(1)
        if cmd in ("cancel", "close"):
            # whatever was going on ends here: the capture, the answer still
            # being written (dropped when it comes), the voice mid-sentence
            self.turn += 1
            p = self.player
            if p is not None and p.poll() is None:
                p.terminate()
            self.bus.emit("state", state="idle", dismissed=True)
            return None
        if cmd == "forget":                # the pop-up's / the CLI's "forget my voice"
            self.vid.forget()
            memory.log_decision("voice", "voice ID", "forgotten", "the owner deleted the voiceprint")
            self._config()
        if cmd == "status":
            self._config()
        return cap

    def _woken(self):
        import numpy as np
        if self.busy.is_set():
            return None
        if session_locked():               # nothing answers past the lock screen
            self.bus.emit("ignored", reason="locked")
            return None
        audio = speech_part(np.concatenate(list(self.ring)[-20:]))
        ok, score = self.vid.accepts(self.e.embedding(audio))
        memory.log_decision("voice", "wake", "accepted" if ok else "not the owner's voice",
                            f"similarity {score:.2f} (threshold {self.vid.threshold:.2f})")
        if not ok:
            self.bus.emit("ignored", reason="voice", similarity=round(score, 2))
            return None                            # a friend's "hey guard": nothing shows
        # the question may already have started ("Hey Guard, what's …"): keep
        # the last second; the wake phrase is cut from the transcript
        return self._start_listening(np_concat(list(self.ring)[-10:]), verified=self.vid.enrolled)

    def _start_listening(self, preroll, verified: bool = False):
        self.turn += 1
        self.e.vad.reset()
        # verified: Voice ID matched this wake (the pop-up says so)
        self.bus.emit("state", state="listening", voiceid=self.vid.enrolled, verified=verified)
        return {"kind": "question", "audio": [preroll] if len(preroll) else [], "t": 0.0,
                "spoke": False, "quiet": 0.0}

    def _start_enroll_step(self, step: int):
        self.e.vad.reset()
        phrase = WAKE_WORD().strip()
        prompts = [f"Say “{phrase.title()}”"] * 3 + [
            f"Say “{phrase.title()}, what's my VPN status?”",
            f"Say “{phrase.title()}, is this network safe?”"]
        self.bus.emit("enroll", step=step, of=ENROLL_STEPS, prompt=prompts[step - 1], status="listening")
        return {"kind": "enroll", "step": step, "audio": [], "t": 0.0, "spoke": False, "quiet": 0.0}

    def _capture(self, cap: dict, chunk):
        import numpy as np
        cap["t"] += CHUNK / SR
        self.e.vad.accept_waveform(chunk)
        speech = self.e.vad.is_speech_detected()
        level = float(min(1.0, np.sqrt((chunk ** 2).mean()) * 12))
        self.bus.emit("level", v=round(level, 3))
        cap["audio"].append(chunk)       # all of it: the VAD confirms speech ~150 ms late
        if speech:
            cap["spoke"], cap["quiet"] = True, 0.0
        elif cap["spoke"]:
            cap["quiet"] += CHUNK / SR
        done = cap["spoke"] and cap["quiet"] >= self.END_SILENCE
        if not cap["spoke"] and cap["t"] >= (10.0 if cap["kind"] == "enroll" else self.LISTEN_WAIT):
            if cap["kind"] == "enroll":
                self.bus.emit("enroll", step=cap["step"], of=ENROLL_STEPS, status="timeout",
                              msg="I didn't hear anything — enrollment stopped.")
            else:
                self.bus.emit("state", state="idle", note="I didn't catch that.")
            return None
        if not (done or cap["t"] >= self.MAX_QUESTION):
            return cap
        audio = speech_part(np.concatenate(cap["audio"])) if cap["audio"] else np.zeros(1, np.float32)
        if cap["kind"] == "enroll":
            return self._enroll_sample(cap, audio)
        self.busy.set()
        threading.Thread(target=self._think, args=(audio, self.turn), daemon=True).start()
        return None

    def _enroll_sample(self, cap: dict, audio):
        step = cap["step"]
        if len(audio) < 0.6 * SR or not self.e.says_wake(audio):
            self.bus.emit("enroll", step=step, of=ENROLL_STEPS, status="retry",
                          msg=f"I didn't hear “{WAKE_WORD().title()}” — once more, please.")
            return self._start_enroll_step(step)
        self.enroll_embs.append(self.e.embedding(speech_part(audio)))
        self.bus.emit("enroll", step=step, of=ENROLL_STEPS, status="ok")
        if step < ENROLL_STEPS:
            return self._start_enroll_step(step + 1)
        threshold = self.vid.save(self.enroll_embs)
        memory.log_decision("voice", "voice ID", "enrolled", f"{ENROLL_STEPS} samples, threshold {threshold:.2f}")
        self.bus.emit("enrolled", threshold=round(threshold, 2))
        self._config()
        self.bus.emit("state", state="idle")
        return None

    def _think(self, audio, turn: int) -> None:
        def emit(type_, **kw):            # nothing for a turn that was ✕-ed
            if self.turn == turn:
                self.bus.emit(type_, **kw)
            return self.turn == turn
        try:
            emit("state", state="thinking")
            try:
                text = self.e.transcribe(audio)
            except Exception as e:  # noqa: BLE001 — engines missing, model not fetched
                emit("state", state="error", note=f"Speech-to-text isn't ready: {e}")
                return
            text = strip_wake(text, WAKE_WORD())
            if not text:
                emit("state", state="idle", note="I didn't catch that.")
                return
            if not emit("heard", text=text):
                return
            if not self.answer:
                emit("state", state="answer")
                return
            provider = state.active_provider(config_default="mock")
            if provider == "mock":
                emit("answer", text="I need a brain first — pick one in VeloGuard setup.",
                     brain=brain_label(provider))
                emit("state", state="answer")
                return
            facts = situation()
            question = f"Right now: {facts}.\n\n{text}" if facts else text
            try:
                adapter = get_adapter(provider, **state.adapter_config(provider))
                reply = adapter.complete(owner_prompt.with_owner(VOICE_SYSTEM), question, 300).strip()
            except Exception as e:  # noqa: BLE001 — offline, signed out, …
                emit("state", state="error", note=f"{brain_label(provider)} couldn't answer: {e}")
                return
            if not emit("answer", text=reply, brain=brain_label(provider)):
                return
            aloud = should_speak(CONTEXT(), adapter)
            emit("state", state="speaking" if aloud else "answer")
            if aloud and self.turn == turn:
                def started(p):
                    self.player = p
                    if self.turn != turn:      # ✕ while Piper was still rendering
                        p.terminate()
                try:
                    speak(reply, started)
                finally:
                    self.player = None
                emit("state", state="answer")
            memory.log_decision("voice", text[:60], "answered", "spoke" if aloud else "silent")
        finally:
            self.busy.clear()


def strip_wake(text: str, phrase: str) -> str:
    """'Hey Guard, check my firewall' → 'check my firewall' (also when only the
    phrase's tail made it into the recording: 'guard, check …')."""
    words = [re.escape(w) for w in phrase.lower().split()]
    if not words:
        return text.strip()
    tail = "".join(f"(?:{w}\\W+)?" for w in words[:-1]) + words[-1]
    return re.sub(rf"^\W*(?:{tail})\b\W*", "", text.strip(), flags=re.I).strip()


def np_concat(parts):
    import numpy as np
    return np.concatenate(parts) if parts else np.zeros(0, np.float32)


# --- entry points (guardd voice …) -------------------------------------------

def load_engines(models: Path):
    """(engines, problem): listening for the person's phrase — or, when the
    spotter can't spell it, for the built-in one (there's nothing else it could
    spot), with why. Each start tries the person's phrase again."""
    global _wake_fallback
    _wake_fallback = None
    try:
        return Engines(models, WAKE_WORD()), None
    except WakePhraseError as e:
        _wake_fallback = DEFAULT_WAKE
        return Engines(models, DEFAULT_WAKE), str(e)


def tell_wake_problem(problem: str) -> None:
    """On screen, not only in the journal: whoever picked the phrase would
    otherwise just find it never wakes anything."""
    if not shutil.which("notify-send"):
        return
    try:
        subprocess.run(["notify-send", "-a", "VeloGuard", "-i", "audio-input-microphone",
                        "Hey Guard can't listen for your wake phrase",
                        (f"{problem}. Until you pick another (veloguard setup), say "
                         f"“{DEFAULT_WAKE.title()}”.")],
                       capture_output=True, timeout=10, check=False)
    except (OSError, subprocess.SubprocessError):
        pass


def run(once: bool = False, inputs: list[str] | None = None, fast: bool = False,
        terminal: bool | None = None, answer: bool = True) -> int:
    """The daemon (veloguard-voice.service runs this) — or, with inputs, a
    test run over WAV files that prints its events."""
    try:
        engines, problem = load_engines(models_dir())
    except (ImportError, StopIteration, OSError, ValueError) as e:
        print(f"voice: engines not ready ({e}) — run: sudo /opt/veloguard/provision/install-voice.sh",
              file=sys.stderr)
        return 2
    term = bool(inputs) if terminal is None else terminal
    if problem:
        print(f"voice: {problem} — listening for '{DEFAULT_WAKE}' instead "
              "(pick another phrase: veloguard setup)", file=sys.stderr)
        if not term:
            tell_wake_problem(problem)
    bus = TermBus() if term else Bus()
    mic = Mic(inputs, fast)
    a = Assistant(bus, engines, VoiceID(), mic, answer=answer)
    # Whisper loads in the background, so the first question isn't the slow one
    threading.Thread(target=_preload, args=(engines,), daemon=True).start()
    if not term:
        print(f"🎙️  VeloGuard voice — wake word '{WAKE_WORD()}', Voice ID "
              f"{'on' if a.vid.enrolled else 'not set up'}; pop-ups on {SOCKET}", flush=True)
    try:
        a.run()
    except KeyboardInterrupt:
        pass
    finally:
        mic.close()
        bus.close()
    return 0


def _preload(engines: Engines) -> None:
    try:
        import numpy as np
        engines.transcribe(np.zeros(SR // 2, np.float32))
    except Exception:  # noqa: BLE001 — not installed yet: the pop-up says so when asked
        pass


def enroll_from_files(files: list[str]) -> int:
    """Enroll from recordings (tests, or a person who'd rather record first)."""
    engines = Engines(models_dir(), WAKE_WORD())
    import soundfile as sf
    embs = []
    for f in files:
        a, sr = sf.read(f, dtype="float32")
        if sr != SR or not engines.says_wake(a):
            print(f"  {f}: skipped (no '{WAKE_WORD()}' heard, or not {SR} Hz)")
            continue
        embs.append(engines.embedding(speech_part(a)))
    if len(embs) < 3:
        print("voice ID: need at least 3 good samples")
        return 2
    t = VoiceID().save(embs)
    print(f"voice ID: enrolled from {len(embs)} samples, threshold {t:.2f}")
    return 0


def status() -> int:
    vid = VoiceID()
    m = models_dir()
    print(f"wake phrase : {WAKE_WORD()!r}")
    print(f"voice ID    : {'enrolled (threshold %.2f)' % vid.threshold if vid.enrolled else 'not set up — veloguard-voice enroll'}")
    print(f"models      : {m if (m / 'kws').is_dir() else 'missing — sudo /opt/veloguard/provision/install-voice.sh'}")
    print(f"pop-ups     : {SOCKET} ({'live' if SOCKET.exists() else 'daemon not running'})")
    return 0
