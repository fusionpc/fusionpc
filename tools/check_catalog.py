"""Checks that every program in the Catalog (config/programs.json) can be installed on this PC: WinGet
finds exactly its id in the catalog's source (`winget`, or `msstore` where the entry says so) with an
installer for this PC, and that installer's download answers. Nothing is downloaded in full and
nothing is installed. Microsoft Store apps have no download link; finding them is the check.

It prints one line per program and a summary; the exit code is the number that failed.

Run: python tools/check_catalog.py [--only <id> ...]
"""
import concurrent.futures
import json
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CATALOG = ROOT / "config" / "programs.json"
AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) FusionPC-catalog-check"


def show(program):
    """What `winget show` says about the program in its source: (installer type, url) or a reason."""
    source = program.get("source", "winget")
    out = subprocess.run(
        ["winget", "show", "--id", program["id"], "--exact", "--source", source,
         "--accept-source-agreements", "--disable-interactivity"],
        capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180,
    )
    text = out.stdout
    if out.returncode != 0 or "Found " not in text:
        last = [line for line in text.splitlines() if line.strip()][-1:] or ["no answer"]
        return None, f"WinGet did not find it in {source}: {last[0].strip()}"
    kind = url = None
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("Installer Type:"):
            kind = stripped.split(":", 1)[1].strip()
        elif stripped.startswith("Installer Url:"):
            url = stripped.split(":", 1)[1].strip()
    return (kind, url), None


def answers(url):
    """Whether the download starts: the status of a request for its first byte."""
    request = urllib.request.Request(url, headers={"User-Agent": AGENT, "Range": "bytes=0-0"})
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.status in (200, 206), str(response.status)
    except urllib.error.HTTPError as e:
        return False, f"HTTP {e.code}"
    except Exception as e:  # noqa: BLE001 - any failure is a failed check
        return False, str(e)


def check(program):
    found, why = show(program)
    if why:
        return False, why
    kind, url = found
    if program.get("source") == "msstore":
        return True, f"Microsoft Store ({kind or 'msstore'})"
    if not url:
        return False, "WinGet gives no installer for this PC"
    fine, status = answers(url)
    return fine, f"{kind}, download {status}: {url}"


def main():
    catalog = json.loads(CATALOG.read_text(encoding="utf-8-sig"))
    programs = catalog["programs"]
    if "--only" in sys.argv:
        only = {a.lower() for a in sys.argv[sys.argv.index("--only") + 1:]}
        programs = [p for p in programs if p["id"].lower() in only]
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        results = pool.map(lambda p: (p, check(p)), programs)
        for program, (fine, said) in results:
            failed += not fine
            print(f"{'ok    ' if fine else 'FAILED'} {program['id']}: {said}", flush=True)
    print(f"\n{len(programs)} programs, {failed} failed")
    return failed


if __name__ == "__main__":
    sys.exit(main())
