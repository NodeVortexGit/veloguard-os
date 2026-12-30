#!/usr/bin/env bash
#
# VeloGuardOS — "Hey Guard": the voice engines (OPTIONAL; opt-in). Everything
# runs locally, on the CPU, in USERSPACE. The program is veloguard-voiced
# (rust/voice), already here; this fetches what it runs on — sherpa-onnx's
# library and, for it:
#
#   wake      a keyword spotter (streaming zipformer, 3.3 M params, int8): any
#             wake phrase, no training — `veloguard setup` sets it
#   voice ID  a speaker embedding (CAM++, VoxCeleb): Voice Match-style
#             enrollment, then only your voice wakes it (veloguard-voice enroll)
#   VAD       silero: the spotter runs only while someone speaks
#   STT       Whisper (base.en, int8)
#   TTS       Piper (en_US-lessac-medium)
#
# About 260 MB, into /opt/veloguard/voice-models (root-owned, read-only, SHA-256
# checked; updates leave it alone). Nothing listens until a person turns it on
# for themselves: veloguard-voice on. Run again, it fetches only what's missing.
#
#   sudo ./install-voice.sh
#
set -euo pipefail
say()  { printf '\033[1;36m[veloguard]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[veloguard]\033[0m %s\n' "$*" >&2; }
[ "$(id -u)" -eq 0 ] || { warn "run as root (sudo)"; exit 1; }
umask 022

MODELS="${VELOGUARD_VOICE_MODELS:-/opt/veloguard/voice-models}"
SHERPA=https://github.com/k2-fsa/sherpa-onnx/releases/download
WHISPER=https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base.en/resolve/main

# The library, exactly the version veloguard-voiced is written for
# (rust/voice/src/sherpa.rs: VERSION), out of its Python wheel: a plain zip.
case "$(uname -m)" in
  x86_64)  LIB=b6/ca/e27c1fb5c54b181d4a5450f3d5c789d9da02eb42dc9b20cfdab5dda4c864/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_x86_64.whl
           LIB_SUM=4da90acf435373d7b2ba9cc0be806e7e274d28f63f5780880b5dea6721626e36 ;;
  aarch64) LIB=9c/72/02227b14cd3fb3d504a8814ad144ed321a53331948c893821e02f4abb1d7/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_aarch64.whl
           LIB_SUM=a51a03d55c376c32e15dd63ea852236042ba91a5cd73e253bbf7cf21f6582ba9 ;;
  *)       warn "no voice engines for $(uname -m)"; exit 1 ;;
esac

# fetch FILE SHA256 URL — download, check, then move into place (never a
# half-written or unverified model where the listener would load it)
fetch() {
  local dest="$MODELS/$1" sum="$2" url="$3" tmp
  [ -f "$dest" ] && echo "$sum  $dest" | sha256sum -c --status - && return 0
  mkdir -p "${dest%/*}"
  tmp="$(mktemp "$dest.XXXXXX")"
  curl -fsSL --retry 3 --max-time 900 -o "$tmp" "$url" || { rm -f "$tmp"; warn "download failed: $url"; return 1; }
  if ! echo "$sum  $tmp" | sha256sum -c --status -; then
    rm -f "$tmp"; warn "checksum mismatch: $url — not installed"; return 1
  fi
  chmod 644 "$tmp"; mv "$tmp" "$dest"
}

# unpack DIR SHA256 URL ARG… — an archive's files (ARG: which, for bsdtar), all
# or none of them, unless that very archive is what's there
unpack() {
  local dir="$MODELS/$1" sum="$2"
  [ "$(cat "$dir/.from" 2>/dev/null)" = "$sum" ] && return 0
  fetch "$1.archive" "$sum" "$3" || return 1
  rm -rf "$dir.new"; mkdir -p "$dir.new"
  bsdtar -xf "$dir.archive" -C "$dir.new" --no-same-owner "${@:4}" || { warn "couldn't unpack $3"; return 1; }
  echo "$sum" >"$dir.new/.from"
  rm -rf "$dir"; mv "$dir.new" "$dir"; rm -f "$dir.archive"
}

# The microphone comes through PipeWire's PulseAudio side (parecord), else ALSA.
if command -v pacman >/dev/null; then
  pacman -S --noconfirm --needed libpulse alsa-utils libarchive >/dev/null 2>&1 \
    || warn "couldn't add libpulse/alsa-utils — the listener needs parecord or arecord"
fi

say "fetching the voice engines into $MODELS …"
KWS=sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01
jobs=()
unpack lib "$LIB_SUM" "https://files.pythonhosted.org/packages/$LIB" --strip-components 2 \
  'sherpa_onnx/lib/libsherpa-onnx-c-api.so' 'sherpa_onnx/lib/libonnxruntime.so*' & jobs+=($!)
unpack "kws/$KWS" f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a \
  "$SHERPA/kws-models/$KWS.tar.bz2" --strip-components 1 --exclude '*/test_wavs' & jobs+=($!)
unpack piper 9e3febfacf0abf4270172d2958bcec246032b7e88efc2720840cc80c93de334e \
  "$SHERPA/tts-models/vits-piper-en_US-lessac-medium.tar.bz2" --strip-components 1 -s '/en_US-lessac-medium\.onnx/voice.onnx/' & jobs+=($!)
fetch spk/campplus.onnx 98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5 \
  "$SHERPA/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx" & jobs+=($!)
fetch vad/silero_vad.onnx 9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6 \
  "$SHERPA/asr-models/silero_vad.onnx" & jobs+=($!)
fetch whisper/base.en/base.en-encoder.int8.onnx ef6b936f4c9b1d90a3b68634b60c4ed8576b26172b33c2535ec0e933c9edb823 \
  "$WHISPER/base.en-encoder.int8.onnx" & jobs+=($!)
fetch whisper/base.en/base.en-decoder.int8.onnx f7162ad6db2dbef16cfaeaa7f945b9d7dd9c1b8d472f6aca82f2273d185e4d41 \
  "$WHISPER/base.en-decoder.int8.onnx" & jobs+=($!)
fetch whisper/base.en/base.en-tokens.txt 306cd27f03c1a714eca7108e03d66b7dc042abe8c258b44c199a7ed9838dd930 \
  "$WHISPER/base.en-tokens.txt" & jobs+=($!)
failed=0
for j in "${jobs[@]}"; do wait "$j" || failed=1; done
[ "$failed" = 0 ] || { warn "the voice engines aren't complete — run this again (it keeps what it has)"; exit 1; }
# what the Python assistant of before had here
rm -f "$MODELS"/whisper/base.en/{model.bin,config.json,tokenizer.json,vocabulary.txt}
chmod -R a+rX "$MODELS"

say "Voice is installed. Each person turns it on for themselves:"
say "  veloguard-voice on        # listen for “Hey Guard” (also: the quick panel's Hey Guard tile)"
say "  veloguard-voice enroll    # Voice ID: only your voice wakes it"
say "Another voice to answer with: VELOGUARD_TTS=cmd and VELOGUARD_TTS_CMD (see veloguard/README.md)."
