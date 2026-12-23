"""Write the license texts of AudioNote and every crate it links to one file."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
TARGET = "aarch64-apple-darwin"
LICENSE_NAME = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense)([-._].*)?", re.I)
RULE = "=" * 78


def cargo(*args):
    command = [os.environ.get("CARGO", "cargo"), *args]
    return subprocess.run(command, cwd=ROOT, capture_output=True, check=True, text=True).stdout


def license_files(directory):
    # lame-* holds the LAME sources that mp3lame-sys compiles into the application.
    folders = [directory, *sorted(directory.glob("lame-*"))]
    return [path for folder in folders for path in sorted(folder.iterdir())
            if path.is_file() and LICENSE_NAME.fullmatch(path.name) and path.suffix != ".rs"]


def main():
    output = Path(sys.argv[1])
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--filter-platform", TARGET))
    tree = cargo("tree", "--locked", "--target", TARGET, "-e", "normal", "--prefix", "none",
                 "-f", "{p}")
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    mit = (ROOT / "LICENSE").read_text()
    mit_terms = mit[mit.index("Permission is hereby granted"):].strip()

    sections = [
        "AudioNote\n\n" + mit.strip(),
        "Relinking LAME\n\n"
        "AudioNote statically links LAME through mp3lame-encoder and mp3lame-sys. To use a\n"
        "modified version, change those crates and rebuild with bundle/build-app.sh.\n"
        "Source and build scripts: https://github.com/stormaker/AudioNote",
    ]
    count = 0
    for package in sorted(metadata["packages"], key=lambda item: (item["name"], item["version"])):
        if package["name"] == "audionote" or (package["name"], "v" + package["version"]) not in linked:
            continue
        count += 1
        directory = Path(package["manifest_path"]).parent
        heading = (f"{package['name']} {package['version']}\nLicense: {package['license']}\n"
                   f"Source: {package['repository'] or 'https://crates.io/crates/' + package['name']}")
        texts = [f"--- {path.relative_to(directory)} ---\n\n{path.read_text(errors='replace').strip()}"
                 for path in license_files(directory)]
        if not texts:
            if "MIT" not in re.split(r" OR |/", package["license"] or ""):
                raise SystemExit(f"No license text found for {package['name']} {package['version']}")
            holders = ", ".join(package["authors"]) or f"The {package['name']} contributors"
            texts = ["The package ships no license file. Used under its declared MIT option.\n\n"
                     f"Copyright (c) {holders}\n\n{mit_terms}"]
        sections.append("\n\n".join([heading, *texts]))
    if count != len(linked) - 1:
        raise SystemExit(f"Found {count} of {len(linked) - 1} linked packages")
    sections.append("GNU General Public License 3.0, incorporated by the LGPL-3.0 terms above\n\n"
                    + (ROOT / "bundle/licenses/GPL-3.0.txt").read_text().strip())
    output.write_text(f"\n\n{RULE}\n".join(sections) + "\n")
    print(f"Collected licenses for {count} packages")


if __name__ == "__main__":
    main()
