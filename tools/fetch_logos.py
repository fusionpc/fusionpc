"""Downloads the Catalog's program logos again at the best quality their makers publish, and writes
them 256 pixels square to crates/app/assets/logos.

For each logo listed in THIRD-PARTY-NOTICES.md ("Program logos") it looks at the source named there,
at the icons the program's homepage (config/programs.json) declares (<link rel="icon"> and
"apple-touch-icon" with their sizes, and the web app manifest's icons), and for some projects at
their GitHub organisation's picture (`GITHUB`) or logo files in their source repository
(`REPOSITORY`). For programs whose maker publishes no large logo at all (`INSTALLER`) it reads the
icon out of the installer winget uses: downloaded into memory, never saved or run. It keeps the largest, an
SVG first, so only a maker's own published icon is ever used. Edge draws it (headless, nothing
shown) into a 256 x 256 square, centred, aspect kept.

It prints, per logo, where the picture came from and how big the original was; one under 128
pixels is marked "small" so a person can look for a better source. Empty margins around the picture
are cut away, so a package tile's logo fills the square like the others; `KEEP` lists logos left
as they are. With --write it saves the
PNGs and updates the sources in THIRD-PARTY-NOTICES.md; without it nothing is written.

Run: python tools/fetch_logos.py [--write] [--only <id> ...]
"""
import base64
import concurrent.futures
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.error
import urllib.request
import zipfile
import io
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOGOS = ROOT / "crates" / "app" / "assets" / "logos"
NOTICES = ROOT / "THIRD-PARTY-NOTICES.md"
CATALOG = ROOT / "config" / "programs.json"
SIZE = 256
SMALL = 128
AGENT = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) FusionPC-logo-fetch"
PREFIX = "- `crates/app/assets/logos/"


def widths(text):
    """The widths of the WxH sizes in `text` ("16x16 32x32" gives 16 and 32)."""
    found = []
    for word in re.split(r"[^0-9A-Za-z]+", text):
        width, x, height = word.lower().partition("x")
        if x and width.isdigit() and height.isdigit():
            found.append(int(width))
    return found


def notice_line(line):
    """A logo's line in THIRD-PARTY-NOTICES.md as file, name, url and rest, or None for any other line.

    Split by hand rather than with one regular expression, which backtracks on long lines."""
    if not line.startswith(PREFIX):
        return None
    file, sep, rest = line[len(PREFIX):].partition("`: ")
    name, sep2, tail = rest.partition(", from ")
    if not (file and sep and name and sep2 and tail and not tail[0].isspace()):
        return None
    url = tail.split(maxsplit=1)[0]
    return {"file": file, "name": name, "url": url, "rest": tail[len(url):]}


def get(url, limit=4_000_000):
    request = urllib.request.Request(url, headers={"User-Agent": AGENT, "Accept": "*/*"})
    try:
        with urllib.request.urlopen(request, timeout=60) as answer:
            return answer.read(limit + 1)[:limit], answer.headers.get("Content-Type", ""), answer.geturl()
    except urllib.error.URLError as e:
        if "CERTIFICATE_VERIFY_FAILED" not in str(e):
            raise
    # Python's own certificate list lacks some issuers Windows trusts; Windows' curl uses Windows'.
    done = subprocess.run(["curl.exe", "-sSL", "--max-filesize", str(limit), "-A", AGENT, url],
                          capture_output=True, timeout=600)
    if done.returncode:
        raise OSError(done.stderr.decode("utf-8", "replace"))
    return done.stdout[:limit], "", url


def measure(data):
    """The picture's size in pixels (the largest frame of an ICO), 10**6 for an SVG, 0 if unknown."""
    head = data[:64]
    if head.lstrip()[:5].lower() in (b"<?xml", b"<svg ") or b"<svg" in data[:2000].lower():
        return 10**6
    if head.startswith(b"\x89PNG") and len(head) >= 24:
        return min(struct.unpack(">II", head[16:24]))
    if head[:4] == b"\0\0\1\0" and len(data) >= 6:
        count = struct.unpack("<H", data[4:6])[0]
        best = 0
        for i in range(count):
            entry = data[6 + 16 * i: 22 + 16 * i]
            if len(entry) < 16:
                break
            width = entry[0] or 256
            offset = struct.unpack("<I", entry[12:16])[0]
            frame = data[offset:offset + 24]
            if frame.startswith(b"\x89PNG"):
                width = min(struct.unpack(">II", frame[16:24]))
            best = max(best, width)
        return best
    if head[:3] == b"\xff\xd8\xff":
        i = 2
        while i + 9 < len(data):
            if data[i] != 0xFF:
                break
            marker, length = data[i + 1], struct.unpack(">H", data[i + 2:i + 4])[0]
            if marker in (0xC0, 0xC1, 0xC2):
                h, w = struct.unpack(">HH", data[i + 5:i + 9])
                return min(h, w)
            i += 2 + length
        return 0
    if head[:4] == b"RIFF" and head[8:12] == b"WEBP":
        if head[12:16] == b"VP8X":
            w = int.from_bytes(data[24:27], "little") + 1
            h = int.from_bytes(data[27:30], "little") + 1
            return min(w, h)
        if head[12:16] == b"VP8 ":
            w, h = struct.unpack("<HH", data[26:30])
            return min(w & 0x3FFF, h & 0x3FFF)
        return 0
    return 0


def page_icons(homepage):
    """The icons a homepage declares, as (url, declared size) pairs."""
    try:
        data, _, final = get(homepage, 2_000_000)
    except Exception:
        return []
    html = data.decode("utf-8", "replace")
    found = []
    for tag in re.findall(r"<link\b[^>]*>", html, re.I):
        rel = re.search(r'rel\s*=\s*["\']([^"\']+)', tag, re.I)
        href = re.search(r'href\s*=\s*["\']([^"\']+)', tag, re.I)
        if not rel or not href:
            continue
        rel = rel.group(1).lower()
        url = urllib.parse.urljoin(final, href.group(1).replace("&amp;", "&"))
        if "manifest" in rel:
            try:
                manifest = json.loads(get(url, 500_000)[0])
                for icon in manifest.get("icons", []):
                    found.append((urllib.parse.urljoin(url, icon["src"]), max(widths(icon.get("sizes", "")), default=0)))
            except Exception:
                pass
        elif "icon" in rel:
            found.append((url, max(widths(tag), default=0)))
    return found


# Where a project's own GitHub organisation shows its logo as its picture, a larger copy than its
# site's icon. Only organisations that are the project itself, never a person's account.
GITHUB = {
    "autohotkey.autohotkey": "AutoHotkey", "bruno.bruno": "usebruno", "dropbox.dropbox": "dropbox",
    "gitextensionsteam.gitextensions": "gitextensions", "neovim.neovim": "neovim",
    "obsproject.obsstudio": "obsproject", "openjs.nodejs.lts": "nodejs", "pnpm.pnpm": "pnpm",
    "proton.protonvpn": "ProtonVPN", "sharex.sharex": "ShareX", "spotify.spotify": "spotify",
    "sumatrapdf.sumatrapdf": "sumatrapdfreader", "thedocumentfoundation.libreoffice": "LibreOffice",
    "windirstat.windirstat": "windirstat", "zoom.zoom": "zoom", "openai.codex": "openai",
    "amazon.corretto.21.jdk": "corretto", "digitalscholar.zotero": "zotero",
}


# Logo files the maker publishes beyond its site's icon: in the project's own source repository, or
# in the maker's own icon library. Raw file addresses; the largest of them and the other sources wins.
GH = "https://raw.githubusercontent.com"
# A program's own icon in its source repository, which beats every other source: the maker's site
# icon is the company's logo (ArtCraft's apps all share getartcraft.com's), not the program's.
OWN = {
    f"artcraft.{name.replace('-', '')}": f"{GH}/storytold/{name}/main/assets/app-icon/{name}-1024.png"
    for name in (
        "photocraft", "filmcraft", "effectcraft", "texturecraft", "materialcraft", "cadcraft",
        "wordcraft", "gridcraft", "deckcraft", "craft-anything", "lightcraft", "vectorcraft",
        "designcraft", "pdfcraft", "soundcraft", "figcraft",
    )
}

REPOSITORY = {
    "jamsoftware.treesize.free": ["https://www.jam-software.com/sites/default/files/2017-10/TreeSize.png"],
    "microsoft.visualstudio.community": ["https://visualstudio.microsoft.com/wp-content/uploads/2019/02/BrandVisualStudioWin2019-2.svg"],
    "gimp.gimp.3": [f"{GH}/GNOME/gimp/master/docs/Wilber.svg"],
    "blenderfoundation.blender": [f"{GH}/blender/blender/main/release/freedesktop/icons/scalable/apps/blender.svg"],
    "joplin.joplin": [f"{GH}/laurent22/joplin/dev/Assets/JoplinIcon.svg"],
    "playnite.playnite": [f"{GH}/JosefNemec/Playnite/master/source/Playnite.DesktopApp/Themes/Desktop/Default/Images/applogo.png"],
    "rufus.rufus": [f"{GH}/pbatard/rufus/master/res/appstore/Images/Square150x150Logo.scale-400.png"],
    "klocman.bulkcrapuninstaller": [f"{GH}/Klocman/Bulk-Crap-Uninstaller/master/source/BulkCrapUninstaller/Resources/logo.ico"],
    "deskflow.deskflow": [f"{GH}/deskflow/deskflow/master/deploy/linux/org.deskflow.deskflow.png",
                          f"{GH}/deskflow/deskflow/master/src/apps/res/deskflow.ico"],
    "kitware.cmake": [f"{GH}/Kitware/CMake/master/Source/QtDialog/CMakeSetup.ico",
                      f"{GH}/Kitware/CMake/master/Source/QtDialog/CMakeSetup128.png"],
    "oracle.virtualbox": [f"{GH}/VirtualBox/virtualbox/main/src/VBox/Artwork/OSE/virtualbox.svg"],
    "7zip.7zip": [f"{GH}/ip7z/7zip/main/C/Util/7zipInstall/7zip.ico"],
    "microsoft.onedrive": ["https://res-1.cdn.office.net/files/fabric-cdn-prod_20230815.002/assets/brand-icons/product/svg/onedrive_48x1.svg"],
    "proton.protonauthenticator": [f"{GH}/ProtonMail/WebClients/main/applications/authenticator/src-tauri/app-icon.png"],
}


def raw(url):
    """A github.com file page as the file itself."""
    found = re.match(r"https://github\.com/([^/]+/[^/]+)/blob/(.+)", url)
    return f"https://raw.githubusercontent.com/{found.group(1)}/{found.group(2)}" if found else url


# Programs whose maker publishes no large logo anywhere but in the program itself: the icon is read
# from the installer winget downloads (fetched, never run). Not for installers over INSTALLER_LIMIT.
# Not for an installer whose own icon is a setup box rather than the program's (foobar2000,
# MiniTool Partition Wizard, CrystalDiskInfo, TreeSize, HxD, the Visual C++ runtimes): look at the
# result.
INSTALLER = {
    "7zip.7zip", "mhnexus.hxd", "voidtools.everything", "flux.flux", "irfanskiljan.irfanview",
    "electronicarts.eadesktop", "sylikc.jpegview", "microsoft.teams",
    "microsoft.sysinternals.processexplorer", "anydesk.anydesk", "cloudflare.warp",
    "guru3d.afterburner",
}
INSTALLER_LIMIT = 400_000_000
WINGET = "https://raw.githubusercontent.com/microsoft/winget-pkgs/master/manifests"


def installer_urls(package):
    """The addresses of the newest installers winget has for `package`, x64 first."""
    parts = package.split(".")
    folder = f"manifests/{parts[0][0].lower()}/{'/'.join(parts)}"
    listing = json.loads(get(f"https://api.github.com/repos/microsoft/winget-pkgs/contents/{folder}")[0])
    versions = [item["name"] for item in listing if item["type"] == "dir"]
    number = lambda v: [int(n) if n.isdigit() else -1 for n in re.split(r"[.\-]", v)]
    newest = max(versions, key=number)
    manifest = get(f"{WINGET}/{'/'.join(folder.split('/')[1:])}/{newest}/{package}.installer.yaml")[0].decode("utf-8", "replace")
    # Each InstallerUrl belongs to the Architecture named before it in the same installer entry.
    found, architecture = [], "any"
    for line in manifest.splitlines():
        key, _, value = line.strip().removeprefix("- ").partition(":")
        value = value.strip()
        if key == "Architecture" and value:
            architecture = value
        elif key == "InstallerUrl" and value:
            found.append((architecture, value.split()[0]))
    order = {"x64": 0, "neutral": 1, "x86": 2}
    urls = [url for _, url in sorted(found, key=lambda pair: order.get(pair[0], 3))]
    return list(dict.fromkeys(map(sourceforge_file, urls)))


def sourceforge_file(url):
    """A SourceForge download page as the file itself."""
    found = re.match(r"https://sourceforge\.net/projects/([^/]+)/files/(.+)/download$", url)
    return f"https://master.dl.sourceforge.net/project/{found.group(1)}/{found.group(2)}?viasf=1" if found else url


def msi_icon(data):
    """The largest icon an MSI installer keeps in its Icon table, read with Windows' own msi.dll
    (the file is opened read-only, nothing is installed)."""
    import ctypes
    msi = ctypes.windll.msi
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        path = Path(tmp) / "installer.msi"
        path.write_bytes(data)
        database, view, record = ctypes.c_void_p(), ctypes.c_void_p(), ctypes.c_void_p()
        if msi.MsiOpenDatabaseW(str(path), ctypes.c_wchar_p(None), ctypes.byref(database)):  # read-only
            return None
        best = None
        try:
            if msi.MsiDatabaseOpenViewW(database, "SELECT `Data` FROM `Icon`", ctypes.byref(view)) or msi.MsiViewExecute(view, None):
                return None
            while not msi.MsiViewFetch(view, ctypes.byref(record)):
                chunks = []
                while True:
                    buffer = ctypes.create_string_buffer(65536)
                    size = ctypes.c_uint(65536)
                    if msi.MsiRecordReadStream(record, 1, buffer, ctypes.byref(size)) or size.value == 0:
                        break
                    chunks.append(buffer.raw[:size.value])
                msi.MsiCloseHandle(record)
                stream = b"".join(chunks)
                picture = pe_icon(stream) if stream[:2] == b"MZ" else stream
                if picture and (best is None or measure(picture) > measure(best)):
                    best = picture
        finally:
            if view:
                msi.MsiCloseHandle(view)
            msi.MsiCloseHandle(database)
        return best


def pe_icon(data):
    """The largest icon in a Windows program's resources, as PNG bytes or a one-picture ICO."""
    if data[:2] != b"MZ" or len(data) < 0x40:
        return None
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe:pe + 4] != b"PE\0\0":
        return None
    sections, optional = struct.unpack_from("<H", data, pe + 6)[0], struct.unpack_from("<H", data, pe + 20)[0]
    start = pe + 24
    directories = start + (96 if struct.unpack_from("<H", data, start)[0] == 0x10B else 112)
    resources = struct.unpack_from("<I", data, directories + 16)[0]
    table = start + optional

    def at(rva):
        for i in range(sections):
            size, address, raw_size, raw = struct.unpack_from("<IIII", data, table + 40 * i + 8)
            if address <= rva < address + max(size, raw_size):
                return rva - address + raw
        return None

    base = at(resources)
    if base is None:
        return None

    def children(offset):
        named, numbered = struct.unpack_from("<HH", data, base + offset + 12)
        for i in range(named + numbered):
            yield struct.unpack_from("<II", data, base + offset + 16 + 8 * i)

    def leaves(kind):
        """(id, bytes) of every resource of `kind`, its first language."""
        for type_id, type_dir in children(0):
            if type_id != kind or not type_dir & 0x80000000:
                continue
            for name, name_dir in children(type_dir & 0x7FFFFFFF):
                target = name_dir & 0x7FFFFFFF
                if name_dir & 0x80000000:
                    target = next(children(target))[1] & 0x7FFFFFFF
                rva, size = struct.unpack_from("<II", data, base + target)
                where = at(rva)
                if where is not None:
                    yield name, data[where:where + size]

    pictures = dict(leaves(3))
    best = None
    for _, group in leaves(14):
        count = struct.unpack_from("<H", group, 4)[0]
        for i in range(count):
            width, height, colours, _, planes, bits, size, number = struct.unpack_from("<BBBBHHIH", group, 6 + 14 * i)
            width = width or 256
            picture = pictures.get(number)
            if picture and (best is None or (width, bits) > best[0]):
                best = ((width, bits), width, height or 256, colours, planes, bits, picture)
    if best is None:
        return None
    _, width, height, colours, planes, bits, picture = best
    if picture.startswith(b"\x89PNG"):
        return picture
    entry = struct.pack("<BBBBHHII", width % 256, height % 256, colours, 0, planes, bits, len(picture), 22)
    return struct.pack("<HHH", 0, 1, 1) + entry + picture


def installer_icon(package):
    """The program's icon out of its installer: (where it came from, picture bytes), or None. Each
    installer winget lists is tried, x64 first, until one holds a large icon."""
    best = None
    for url in installer_urls(package)[:4]:
        try:
            found = icon_in(url)
        except Exception:
            continue
        if found and (best is None or measure(found[1]) > measure(best[1])):
            best = found
        if best and measure(best[1]) >= SIZE:
            break
    return best


def icon_in(url):
    """The icon in the installer at `url`: a Windows program, an MSI or an MSIX/zip package."""
    data = get(url, INSTALLER_LIMIT)[0]
    if data[:1] == b"<":
        # A mirror that answers a browser with a download page sends the file to a plain client.
        data = subprocess.run(["curl.exe", "-sSL", url], capture_output=True, timeout=600).stdout
    if len(data) >= INSTALLER_LIMIT:
        return None
    if data[:2] == b"MZ":
        picture = pe_icon(data)
        return (url, picture) if picture else None
    if data[:8] == b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1":
        picture = msi_icon(data)
        return (url, picture) if picture else None
    if data[:2] == b"PK":
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            pngs = [n for n in archive.namelist() if n.lower().endswith(".png")
                    and re.search(r"logo|applist|square", n, re.I) and not re.search(r"wide|splash|badge", n, re.I)]
            if pngs:
                best = max(pngs, key=lambda n: measure(archive.read(n)))
                return (f"{url} ({best})", archive.read(best))
            exes = sorted((n for n in archive.namelist() if n.lower().endswith(".exe")),
                          key=lambda n: -archive.getinfo(n).file_size)
            for name in exes[:3]:
                picture = pe_icon(archive.read(name))
                if picture:
                    return (f"{url} ({name})", picture)
    return None


# Logos kept as they are, with why: the best published source does not suit a light page.
KEEP = {
    "openwhispersystems.signal": "the site icon is white, for dark browser tabs",
}


def best_source(entry, homepage):
    """The largest picture among the recorded source, the homepage's icons and the project's GitHub
    organisation picture: (url, data, size)."""
    candidates = [raw(entry["url"])]
    candidates += REPOSITORY.get(entry["file"][:-4].lower(), [])
    org = GITHUB.get(entry["file"][:-4].lower())
    if org:
        candidates.append(f"https://github.com/{org}.png?size=460")
    # A homepage on GitHub declares GitHub's own icon, not the program's.
    if homepage and urllib.parse.urlparse(homepage).hostname not in ("github.com", "www.github.com"):
        icons = sorted(page_icons(homepage), key=lambda pair: -pair[1])
        candidates += [url for url, _ in icons[:6]]
    own = OWN.get(entry["file"][:-4].lower())
    if own:
        try:
            data, _, _ = get(own)
            if measure(data) > 0:
                return (own, data, measure(data))
        except Exception:
            pass
    best = None
    if entry["file"][:-4].lower() in INSTALLER:
        try:
            found = installer_icon(entry["file"][:-4])
            if found:
                best = (f"the icon in its installer, {found[0]}", found[1], measure(found[1]))
                # The program's own icon at full size beats a maker's site icon, which is often the
                # company's logo rather than the program's.
                if best[2] >= SIZE:
                    return best
        except Exception:
            pass
    for url in dict.fromkeys(candidates):
        try:
            data, kind, _ = get(url)
        except Exception:
            continue
        size = measure(data)
        if "html" in kind.lower() and size == 0:
            continue
        if best is None or size > best[2]:
            best = (url, data, size)
    return best


PAGE = """<!doctype html><meta charset="utf-8"><style>html,body{margin:0;background:transparent;overflow:hidden}canvas{display:block}</style><body><script>
const sources = %(sources)s;
const load = src => new Promise(ok => { const i = new Image(); i.onload = () => ok(i); i.onerror = () => ok(null); i.src = src; });
(async () => {
  for (const [name, src] of Object.entries(sources)) {
    const image = await load(src);
    if (image) {
      // Drawn large first, so the empty margins a package tile carries can be cut away.
      const w0 = image.naturalWidth || 1024, h0 = image.naturalHeight || 1024;
      const big = 1024 / Math.max(w0, h0);
      const full = document.createElement("canvas");
      full.width = Math.round(w0 * big); full.height = Math.round(h0 * big);
      const f = full.getContext("2d"); f.imageSmoothingQuality = "high";
      f.drawImage(image, 0, 0, full.width, full.height);
      const px = f.getImageData(0, 0, full.width, full.height).data;
      let x0 = full.width, y0 = full.height, x1 = -1, y1 = -1;
      for (let y = 0; y < full.height; y++) for (let x = 0; x < full.width; x++) {
        if (px[(y * full.width + x) * 4 + 3] > 8) { x0 = Math.min(x0, x); y0 = Math.min(y0, y); x1 = Math.max(x1, x); y1 = Math.max(y1, y); }
      }
      if (x1 < 0) { x0 = 0; y0 = 0; x1 = full.width - 1; y1 = full.height - 1; }
      const w = x1 - x0 + 1, h = y1 - y0 + 1;
      const c = document.createElement("canvas"); c.width = c.height = %(size)d;
      const g = c.getContext("2d"); g.imageSmoothingQuality = "high";
      const k = %(size)d * 0.94 / Math.max(w, h);
      g.drawImage(full, x0, y0, w, h, (%(size)d - w * k) / 2, (%(size)d - h * k) / 2, w * k, h * k);
      document.body.appendChild(c);
    }
  }
})();
</script></body>"""


def mime(data):
    if measure(data) == 10**6:
        return "image/svg+xml"
    if data[:4] == b"\0\0\1\0":
        return "image/x-icon"
    if data[:3] == b"\xff\xd8\xff":
        return "image/jpeg"
    if data[:4] == b"RIFF":
        return "image/webp"
    return "image/png"


def edge():
    for path in [os.environ.get("EDGE"), shutil.which("msedge"),
                 r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                 r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"]:
        if path and Path(path).is_file():
            return path
    raise SystemExit("Microsoft Edge not found; set EDGE to msedge.exe")


def draw(pictures):
    """Each picture drawn 256 pixels square by Edge, as PNG bytes by file name. Edge draws one page
    per picture and saves it as a screenshot on a transparent background. Edge 157's msedge.exe
    hands the work to another process and returns at once, so its printed output (--dump-dom) is
    lost; the screenshot file is waited for instead."""
    drawn = {}
    for name, data in pictures.items():
        source = f"data:{mime(data)};base64,{base64.b64encode(data).decode()}"
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            html = Path(tmp) / "logo.html"
            html.write_text(PAGE % {"sources": json.dumps({name: source}), "size": SIZE}, encoding="utf-8")
            shot = Path(tmp) / "logo.png"
            subprocess.run([edge(), "--headless=new", "--disable-gpu", f"--user-data-dir={tmp}",
                            "--hide-scrollbars", "--default-background-color=00000000",
                            f"--window-size={SIZE},{SIZE}", "--virtual-time-budget=30000",
                            f"--screenshot={shot}", html.as_uri()],
                           capture_output=True, timeout=300)
            size = -1
            for _ in range(120):
                now = shot.stat().st_size if shot.is_file() else -1
                if now > 0 and now == size:
                    drawn[name] = shot.read_bytes()
                    break
                size = now
                time.sleep(0.5)
    return drawn


def main():
    write = "--write" in sys.argv
    only = {a.lower() for a in sys.argv[sys.argv.index("--only") + 1:]} if "--only" in sys.argv else None
    notices = NOTICES.read_text(encoding="utf-8")
    entries = [e for e in map(notice_line, notices.splitlines()) if e]
    homepages = {p["id"].lower(): p.get("homepage") for p in json.loads(CATALOG.read_text(encoding="utf-8"))["programs"]}
    if only:
        entries = [e for e in entries if e["file"][:-4].lower() in only]
    for e in entries:
        if e["file"][:-4].lower() in KEEP:
            print(f"KEPT   {e['file']}: {KEEP[e['file'][:-4].lower()]}")
    entries = [e for e in entries if e["file"][:-4].lower() not in KEEP]
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        found = list(pool.map(lambda e: best_source(e, homepages.get(e["file"][:-4].lower())), entries))
    pictures = {e["file"]: f[1] for e, f in zip(entries, found) if f}
    drawn = draw(pictures)
    small = 0
    for entry, source in zip(entries, found):
        name = entry["file"]
        if not source or name not in drawn:
            print(f"KEPT   {name}: nothing could be downloaded or drawn")
            continue
        url, _, size = source
        label = "svg" if size == 10**6 else f"{size} px"
        mark = "small" if size < SMALL else "ok   "
        small += size < SMALL
        print(f"{mark}  {name}: {label} from {url}")
        if write:
            (LOGOS / name).write_bytes(drawn[name])
            if url != entry["url"]:
                old = f"- `crates/app/assets/logos/{name}`: {entry['name']}, from {entry['url']}{entry['rest']}"
                notices = notices.replace(old, f"- `crates/app/assets/logos/{name}`: {entry['name']}, from {url}")
    if write:
        notices = notices.replace("downloaded once and made 64 pixels square", "made 256 pixels square by tools/fetch_logos.py")
        NOTICES.write_text(notices, encoding="utf-8", newline="")
    print(f"\n{len(entries)} logos, {small} from an original under {SMALL} px" + ("" if write else " (nothing written; add --write)"))


if __name__ == "__main__":
    main()
