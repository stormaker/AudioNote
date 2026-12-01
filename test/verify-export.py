"""Check every probe export profile with FFprobe and an independent FFmpeg decode."""
import csv
import itertools
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import wave


def run(*command):
    return subprocess.run(command, capture_output=True, check=True).stdout


def decoded_pcm(path):
    return run("ffmpeg", "-v", "error", "-i", path, "-c:a", "pcm_s32le", "-f", "s32le", "-")


def check_profiles(binary, directory):
    source = directory / "源 音频.wav"
    with wave.open(str(source), "wb") as writer:
        writer.setparams((2, 2, 48_000, 0, "NONE", "not compressed"))
        writer.writeframes(b"".join(
            struct.pack("<hh", round(4500 * math.sin(n * math.tau * 503 / 48_000)),
                        round(2500 * math.sin(n * math.tau * 997 / 48_000)))
            for n in range(96_000)
        ))
    for rate, channels in itertools.product((44_100, 48_000), (1, 2)):
        profiles = [
            ("wav", (16, 24)),
            ("flac", (16, 24)),
            ("m4a", (64, 96, 128) if channels == 1 else (128, 192, 256)),
            ("mp3", (96, 128, 192) if channels == 1 else (128, 192, 320)),
        ]
        for codec, specs in profiles:
            for spec in specs:
                output = directory / f"{rate}-{channels}-{spec}.{codec}"
                try:
                    option = "--bits" if codec in ("wav", "flac") else "--kbps"
                    run(binary, "export-wav", source, output, "--rate", str(rate),
                        "--channels", str(channels), option, str(spec))
                    metadata = run("ffprobe", "-v", "error", "-show_streams", "-of", "json", output)
                    stream = json.loads(metadata)["streams"][0]
                    expected = {"wav": f"pcm_s{spec}le", "flac": "flac", "m4a": "aac", "mp3": "mp3"}[codec]
                    assert stream["codec_name"] == expected
                    assert int(stream["sample_rate"]) == rate and stream["channels"] == channels
                    samples = decoded_pcm(output)
                    duration = len(samples) / 4 / channels / rate
                    tolerance = 0.080 if codec in ("m4a", "mp3") else 0.0001
                    assert abs(duration - 2) < tolerance, f"Decoded duration: {duration:.6f}"
                    if codec in ("wav", "flac"):
                        assert int(stream.get("bits_per_raw_sample", stream.get("bits_per_sample"))) == spec
                    if codec == "flac":
                        assert samples == decoded_pcm(output.with_suffix(".wav")), "FLAC differs from reference PCM"
                    if codec == "m4a":
                        assert stream["profile"] == "LC"
                    if codec == "mp3":
                        assert int(stream["bit_rate"]) == spec * 1000
                    yield codec, rate, channels, spec, "pass", expected, stream.get("bit_rate", ""), duration
                except (subprocess.CalledProcessError, AssertionError, KeyError) as error:
                    message = error.stderr.decode(errors="replace").strip() if isinstance(error, subprocess.CalledProcessError) else str(error)
                    yield codec, rate, channels, spec, "fail", message, "", ""


def main():
    binary = Path(sys.argv[1]).resolve(strict=True)
    report = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    with tempfile.TemporaryDirectory(prefix="audionote-native-formats-") as scratch:
        rows = list(check_profiles(binary, Path(scratch)))
    if report:
        with report.open("w", newline="") as handle:
            writer = csv.writer(handle)
            writer.writerow(("format", "rate_hz", "channels", "bits_or_target_kbps", "result", "codec_or_error", "actual_bitrate", "decoded_seconds"))
            writer.writerows(rows)
    failed = [row for row in rows if row[4] != "pass"]
    for row in failed:
        print(row, file=sys.stderr)
    print(f"Passed {len(rows) - len(failed)} of {len(rows)} profiles")
    return bool(failed)


if __name__ == "__main__":
    raise SystemExit(main())
