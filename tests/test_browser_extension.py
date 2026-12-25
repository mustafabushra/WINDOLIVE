"""The browser extension, its bridge and the installer agree with each other.

The extension's id is what lets it start the bridge: it comes from the public
key in clients/chrome-extension/id.pub.pem, and is written in the bridge and
in the file the installer registers with Chrome and Edge.
"""

from __future__ import annotations

import base64
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXT = ROOT / "clients" / "chrome-extension"
HOST = "com.windolive.page"


def _extension_id() -> str:
    pem = (EXT / "id.pub.pem").read_text(encoding="utf-8")
    der = base64.b64decode("".join(line for line in pem.splitlines() if not line.startswith("-----")))
    return "".join(chr(ord("a") + int(c, 16)) for c in hashlib.sha256(der).hexdigest()[:32])


def test_the_bridge_and_the_installer_let_in_the_extension_with_that_key():
    origin = f"chrome-extension://{_extension_id()}/"
    bridge = (ROOT / "clients" / "bridge" / "src" / "main.rs").read_text(encoding="utf-8")
    assert re.search(r"const ORIGINS: \[&str; 1\] = \[\"([^\"]+)\"\];", bridge).group(1) == origin
    host = json.loads((ROOT / "clients" / "windows" / "packaging" / f"{HOST}.json").read_text(encoding="utf-8"))
    assert host["allowed_origins"] == [origin]
    assert host["name"] == HOST and host["type"] == "stdio"
    assert host["path"] == "..\\bin\\windolive-page-bridge.exe"


def test_the_manifest_in_the_tree_has_no_key_and_asks_for_no_more_than_it_uses():
    manifest = json.loads((EXT / "manifest.json").read_text(encoding="utf-8"))
    # The store gives an item its own key; the installer adds ours to its copy.
    assert "key" not in manifest
    assert manifest["manifest_version"] == 3
    assert sorted(manifest["permissions"]) == ["alarms", "nativeMessaging", "scripting"]
    assert manifest["host_permissions"] == ["<all_urls>"]
    assert manifest["incognito"] == "not_allowed"
    assert "content_scripts" not in manifest  # a page is read only when the app asks
    assert manifest["background"] == {"service_worker": "background.js"}


def test_one_name_for_the_bridge_everywhere():
    assert f'const HOST = "{HOST}";' in (EXT / "background.js").read_text(encoding="utf-8")
    wxs = (ROOT / "clients" / "windows" / "packaging" / "Windolive.wxs").read_text(encoding="utf-8")
    for browser in (r"Google\Chrome", r"Microsoft\Edge"):
        assert rf"Software\{browser}\NativeMessagingHosts\{HOST}" in wxs
    assert wxs.count(rf"[INSTALLFOLDER]browser\{HOST}.json") == 2


def test_the_extension_talks_to_nothing_but_the_app():
    for name in ("background.js", "page.js"):
        text = (EXT / name).read_text(encoding="utf-8")
        for word in (
            "fetch(",
            "XMLHttpRequest",
            "WebSocket",
            "sendBeacon",
            "http://",
            "https://",
            "chrome.storage",
            "chrome.cookies",
        ):
            assert word not in text, f"{name} uses {word}"


def test_a_password_box_is_never_read_in_the_page():
    page = (EXT / "page.js").read_text(encoding="utf-8")
    assert 'if (t === "password") return "secure";' in page
    # A secure box keeps its number and has no element behind it.
    assert "known.push(null);" in page
