"""Makes the installer for others: python scripts/release.py

The compiler writes the folders it worked in into the program. This replaces them, builds, and checks the program and the
repository for anything private. The result is release/Otium-Code-Setup.exe with its SHA-256.
"""
import hashlib, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
cargo = os.environ.get("CARGO_HOME") or str(Path.home() / ".cargo")
rustup = os.environ.get("RUSTUP_HOME") or str(Path.home() / ".rustup")
target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "src-tauri/target")
# The last one that fits wins, so the widest comes first.
flags = "\x1f".join(f"--remap-path-prefix={a}={b}" for a, b in ((str(Path.home()), "home"), (str(ROOT), "otium-code"), (rustup, "rustup"), (cargo, "cargo")))
subprocess.run("npx tauri build", shell=True, check=True, cwd=ROOT, env=os.environ | {"CARGO_ENCODED_RUSTFLAGS": flags})
made = max((target / "release/bundle/nsis").glob("*-setup.exe"), key=lambda f: f.stat().st_mtime)
# The installer is compressed, so its program is checked instead.
if subprocess.run([sys.executable, ROOT / "scripts/check_public.py", target / "release/otium-code.exe"]).returncode:
    sys.exit("Not ready to publish.")
out = ROOT / "release"
out.mkdir(exist_ok=True)
shutil.copyfile(made, out / "Otium-Code-Setup.exe")
sha = hashlib.sha256((out / "Otium-Code-Setup.exe").read_bytes()).hexdigest()
(out / "SHA256.txt").write_text(f"{sha}  Otium-Code-Setup.exe\n", encoding="utf-8", newline="\n")
print(made.name, sha)
