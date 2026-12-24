"""Stops anything private from being published. Run it before a push or a release:

    python scripts/check_public.py [installed program or other file ...]

It looks through every file git tracks, every commit's author and message, and the files named after it, for tokens, keys,
email addresses and personal folders. Words of your own (names, employers, customers) go one per line into .private-words,
which git ignores. Exit code 1 means something was found.
"""
import getpass, json, re, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOKENS = {
    "Anthropic key": rb"sk-ant-[\w-]{20,}", "OpenAI key": rb"sk-(?:proj-)?[A-Za-z0-9]{32,}", "GitHub token": rb"gh[pousr]_[A-Za-z0-9]{30,}|github_pat_\w{30,}",
    "Atlassian token": rb"AT(?:ATT|CTT|BB)[\w=-]{24,}", "GitLab token": rb"glpat-[\w-]{18,}", "AWS key": rb"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b", "Google key": rb"AIza[\w-]{35}",
    "Slack token": rb"xox[abprs]-[\w-]{10,}", "Private key": rb"-----BEGIN [A-Z ]*PRIVATE KEY-----\s+[A-Za-z0-9+/]{20}", "Signed token": rb"eyJ[\w-]{15,}\.eyJ[\w-]{15,}\.[\w-]{10,}",
    "Password in an address": rb"https?://[^\s/:@\"'{}<>]+:[^\s/@\"'{}<>]{8,}@",
}
EMAIL = re.compile(rb"[\w.+-]+@[\w-]+(?:\.[\w-]+)*\.(?:com|net|org|io|dev|money|co|in|ai|app)\b", re.I)
EMAIL_OK = re.compile(rb"^[\d*+]+@users\.noreply\.github\.com$|@(?:example\.(?:com|org|net)|users\.noreply\.github\.com|anthropic\.com|acme\.com)$|^(?:git|me|x-token|x-access-token|oauth2)@(?:github|bitbucket|gitlab)\.(?:com|org)$", re.I)
SKIP_EMAIL = ("package-lock.json", "Cargo.lock")
words = ROOT / ".private-words"
own = {getpass.getuser()} | ({w.strip() for w in words.read_text(encoding="utf-8").splitlines()} if words.exists() else set())
own = [w for w in own if len(w) > 2 and w.lower() not in ("runneradmin", "root", "user", "admin")]
found = []
# The repository's owner is public.
owner = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))["homepage"].split("/")[3].encode()


def look(name, data, emails=True):
    data = re.sub(re.escape(owner), b"*" * len(owner), data, flags=re.I)
    line = lambda at: data.count(b"\n", 0, at) + 1
    # The text itself is not printed, so a token doesn't end up in a log.
    for kind, rx in TOKENS.items():
        found.extend(f"{name}:{line(m.start())}  {kind}" for m in re.finditer(rx, data))
    for w in own:
        # From the start of a word, so that a short name isn't found inside a longer word.
        for rx in (rb"(?<![A-Za-z])" + re.escape(w.encode()), rb"(?<![A-Za-z]\0)" + re.escape(w.encode("utf-16le"))):
            found.extend(f"{name}:{line(m.start())}  private word {own.index(w) + 1}" for m in list(re.finditer(rx, data, re.I))[:3])
    if emails:
        found.extend(f"{name}:{line(m.start())}  email address" for m in EMAIL.finditer(data) if not EMAIL_OK.search(m.group()))


git = lambda *a: subprocess.run(["git", "-C", str(ROOT), *a], capture_output=True, check=True).stdout
files = [f for f in git("ls-files", "-z").decode().split("\0") if f]
for f in files:
    p = ROOT / f
    if p.is_file():
        look(f, f.encode() + b"\n" + p.read_bytes(), not f.endswith(SKIP_EMAIL) and p.suffix not in (".png", ".ico", ".icns", ".pdf"))
    if re.search(r"(^|/)(\.env(\..*)?|secret\.key|.*\.(pem|pfx|p12|db|key))$", f):
        found.append(f"{f}  shouldn't be in git")
if subprocess.run(["git", "-C", str(ROOT), "rev-parse", "-q", "--verify", "HEAD"], capture_output=True).returncode == 0:
    look("commits", git("log", "--all", "--format=%an %ae %cn %ce%n%B"))
    look("history", git("log", "--all", "-p", "--no-color", "--format=", "--", ".", *(f":!{x}" for x in ("package-lock.json", "src-tauri/Cargo.lock"))), False)
for f in sys.argv[1:]:
    look(Path(f).name, Path(f).read_bytes(), False)
print("\n".join(dict.fromkeys(found)) or f"Nothing private found in {len(files)} files, the commits and {len(sys.argv) - 1} more.")
sys.exit(bool(found))
