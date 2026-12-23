#!/usr/bin/env bash
set -euo pipefail

workflow=.github/workflows/beta-build.yml
grep -Fq 'cp default_settings.conf dist/Vimbatim-Windows/' "$workflow"
! grep -Fq 'cp settings.conf dist/Vimbatim-Windows/' "$workflow"

# cargo-generate-rpm requires both fields, even when Cargo itself does not.
python3 - <<'PY'
import tomllib
from pathlib import Path
package = tomllib.loads(Path("Cargo.toml").read_text())["package"]
rpm = package["metadata"]["generate-rpm"]
assert rpm.get("license") or package.get("license"), "RPM license metadata missing"
assert rpm.get("summary") or package.get("description"), "RPM summary missing"
PY

# Icon Packaging Checks
# Ensure all icons are tracked
for svg in icons/*.svg; do
    if ! git ls-files --error-unmatch "$svg" >/dev/null 2>&1; then
        echo "Error: $svg is not tracked by Git."
        exit 1
    fi
done

# The OCR models are compiled in.
for f in det.onnx rec_en.onnx dict_en.txt; do
    if ! git ls-files --error-unmatch "assets/ocr/$f" >/dev/null 2>&1; then
        echo "Error: assets/ocr/$f is not tracked by Git."
        exit 1
    fi
done

# Fonts, the dictionary, the OCR models and borrowed code require their licenses to be
# shipped, in every package.
for f in assets/*.LICENSE; do
    if ! git ls-files --error-unmatch "$f" >/dev/null 2>&1; then
        echo "Error: $f is not tracked by Git."
        exit 1
    fi
done
if ! grep -Fq 'cp assets/*.LICENSE dist/Vimbatim-Windows/licenses/' "$workflow"; then
    echo "Error: the Windows zip has no license files."
    exit 1
fi
python3 - <<'PY'
import tomllib
from pathlib import Path
meta = tomllib.loads(Path("Cargo.toml").read_text())["package"]["metadata"]
assert "assets/*.LICENSE" in meta["bundle"]["resources"], "macOS bundle has no license files"
sources = [a["source"] for a in meta["generate-rpm"]["assets"]]
assert "assets/*.LICENSE" in sources, "RPM has no license files"
PY

# Ensure the binary embeds the assets
if ! grep -Fq '.with_assets(' src/lib.rs; then
    echo "Error: Application is not built with VimbatimAssets."
    exit 1
fi

# Ensure icons/ is NOT copied in the CI distribution by asserting it doesn't appear in the cp command
if grep -Fq 'cp -r icons' "$workflow"; then
    echo "Error: icons directory is copied into the distribution but it should be embedded."
    exit 1
fi

