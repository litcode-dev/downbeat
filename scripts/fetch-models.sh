#!/bin/sh
# Downloads the beat model that gets built into the app (83 MB, too big to keep in git).
set -eu
cd "$(dirname "$0")/../assets"
sum=5f810debe53459b559127fb55bbad40035bb47cc567b20e501670f968c770f02
verify() { echo "$sum  $1" | shasum -a 256 -c - >/dev/null 2>&1; }

if verify beat_this.onnx; then
    echo "The beat model is already here."
    exit 0
fi
curl -fL --retry 3 -o beat_this.onnx.part \
    https://github.com/danigb/beat-this-rs/releases/download/model-large/beat_this.onnx
verify beat_this.onnx.part || { echo "The download is damaged. Run this again." >&2; exit 1; }
mv beat_this.onnx.part beat_this.onnx
