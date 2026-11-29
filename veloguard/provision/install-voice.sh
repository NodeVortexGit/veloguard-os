#!/usr/bin/env bash
#
# VeloGuardOS — "Hey Guard": the voice engines (OPTIONAL; opt-in). Everything
# runs locally, on the CPU, in USERSPACE.
#
#   wake      sherpa-onnx keyword spotter (streaming zipformer, 3.3 M params,
#             int8): any wake phrase, no training — `veloguard setup` sets it
#   voice ID  sherpa-onnx speaker embedding (CAM++, VoxCeleb): Voice Match-style
#             enrollment, then only your voice wakes it (veloguard-voice enroll)
#   VAD       silero: the spotter runs only while someone speaks
#   STT       faster-whisper (base.en, int8)
#   TTS       Piper (en_US-lessac-medium); IndexTTS2 is a heavy optional drop-in
#
# Python packages into the VeloGuard venv; the models into
# /opt/veloguard/voice-models (root-owned, read-only, SHA-256 checked). Nothing
# listens until a person turns it on for themselves: veloguard-voice on.
#
#   sudo ./install-voice.sh
#
set -euo pipefail
say()  { printf '\033[1;36m[veloguard]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[veloguard]\033[0m %s\n' "$*" >&2; }
[ "$(id -u)" -eq 0 ] || { warn "run as root (sudo)"; exit 1; }

HOME_DIR="$(cd "$(dirname "$0")/.." && pwd)"
VENV="${VELOGUARD_VENV:-$HOME_DIR/.venv}"
MODELS="${VELOGUARD_VOICE_MODELS:-/opt/veloguard/voice-models}"
SHERPA=https://github.com/k2-fsa/sherpa-onnx/releases/download
PIPER=https://huggingface.co/rhasspy/piper-voices/resolve/main/en/en_US/lessac/medium

# fetch URL DEST SHA256 — download, check, then move into place (never a
# half-written or unverified model where the listener would load it)
fetch() {
  local url="$1" dest="$2" sum="$3" tmp
  [ -f "$dest" ] && echo "$sum  $dest" | sha256sum -c --quiet - 2>/dev/null && return 0
  tmp="$(mktemp "$dest.XXXXXX")"
  curl -fsSL --retry 3 --max-time 900 -o "$tmp" "$url" || { rm -f "$tmp"; warn "download failed: $url"; return 1; }
  if ! echo "$sum  $tmp" | sha256sum -c --quiet -; then
    rm -f "$tmp"; warn "checksum mismatch: $url — not installed"; return 1
  fi
  chmod 644 "$tmp"; mv "$tmp" "$dest"
}

# The microphone comes through PipeWire's PulseAudio side (parecord), else ALSA.
if command -v pacman >/dev/null; then
  pacman -S --noconfirm --needed libpulse alsa-utils >/dev/null 2>&1 \
    || warn "couldn't add libpulse/alsa-utils — the listener needs parecord or arecord"
fi

[ -x "$VENV/bin/pip" ] || { warn "run provision/install-ai-memory.sh first (it builds the venv)"; exit 1; }
say "installing the voice engines into $VENV …"
"$VENV/bin/pip" install --upgrade sherpa-onnx sentencepiece soundfile numpy faster-whisper piper-tts \
  || { warn "the voice engines didn't install"; exit 1; }

say "fetching the models into $MODELS …"
install -d -m 755 "$MODELS"/{kws,spk,vad,piper,whisper}
KWS=sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01
if [ ! -d "$MODELS/kws/$KWS" ]; then
  fetch "$SHERPA/kws-models/$KWS.tar.bz2" "$MODELS/kws/$KWS.tar.bz2" \
    f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a
  tar -xjf "$MODELS/kws/$KWS.tar.bz2" -C "$MODELS/kws" && rm -f "$MODELS/kws/$KWS.tar.bz2"
  rm -rf "$MODELS/kws/$KWS/test_wavs"
fi
fetch "$SHERPA/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx" \
  "$MODELS/spk/campplus.onnx" 98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5
fetch "$SHERPA/asr-models/silero_vad.onnx" \
  "$MODELS/vad/silero_vad.onnx" 9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6
fetch "$PIPER/en_US-lessac-medium.onnx" "$MODELS/piper/voice.onnx" \
  5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f
fetch "$PIPER/en_US-lessac-medium.onnx.json" "$MODELS/piper/voice.onnx.json" \
  efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0
# Whisper: Hugging Face's own LFS checksums are checked by its downloader
"$VENV/bin/python" - "$MODELS/whisper/base.en" <<'PY' || warn "the speech-to-text model will be fetched on first use"
import sys
from faster_whisper import download_model
download_model("base.en", output_dir=sys.argv[1])
print("whisper base.en ready")
PY
chmod -R a+rX "$MODELS"

say "Voice is installed. Each person turns it on for themselves:"
say "  veloguard-voice on        # listen for “Hey Guard” (also: the quick panel's Hey Guard tile)"
say "  veloguard-voice enroll    # Voice ID: only your voice wakes it"
say "Highest-quality TTS (heavy, GPU): pip install indextts2 in the venv, then"
say "  set VELOGUARD_TTS=indextts2 — the assistant uses it as the TTS backend."
