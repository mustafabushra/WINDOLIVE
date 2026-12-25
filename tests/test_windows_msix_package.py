"""The Microsoft Store package (MSIX) of the Windows app.

The package is built and installed on Windows only (the msix CI job:
build-msix.ps1, then check-msix.ps1 on a real machine). These tests read the
files, so a mistake that would only show there, or only when the Store
refuses the upload, fails on any machine first.
"""

from __future__ import annotations

import json
import re
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WIN = ROOT / "clients" / "windows"
PKG = WIN / "packaging"
STORE = PKG / "store"
MANIFEST = (STORE / "AppxManifest.xml").read_text(encoding="utf-8")
BUILD = (PKG / "build-msix.ps1").read_text(encoding="utf-8")
CHECK = (PKG / "check-msix.ps1").read_text(encoding="utf-8")
PACKAGE_RS = (WIN / "src" / "win" / "package.rs").read_text(encoding="utf-8")
CI = (ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")

NS = {
    "f": "http://schemas.microsoft.com/appx/manifest/foundation/windows10",
    "uap": "http://schemas.microsoft.com/appx/manifest/uap/windows10",
    "uap5": "http://schemas.microsoft.com/appx/manifest/uap/windows10/5",
    "rescap": "http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities",
}


def _manifest() -> ET.Element:
    return ET.fromstring(MANIFEST.encode("utf-8"))


def test_the_manifest_takes_its_identity_from_the_build():
    identity = _manifest().find("f:Identity", NS)
    assert identity is not None
    assert identity.attrib == {
        "Name": "@NAME@",
        "Publisher": "@PUBLISHER@",
        "Version": "@VERSION@",
        "ProcessorArchitecture": "x64",
    }
    # Every placeholder in the template is one the build fills, and the
    # build refuses a template with one left over.
    placeholders = set(re.findall(r"@[A-Z_]+@", MANIFEST))
    assert placeholders == {"@NAME@", "@PUBLISHER@", "@PUBLISHER_DISPLAY_NAME@", "@DISPLAY_NAME@", "@VERSION@"}
    for name in placeholders:
        assert f'"{name}"' in BUILD, name
    assert "was not filled" in BUILD


def test_the_identity_file_is_empty_until_partner_center_gives_the_values():
    identity = json.loads((STORE / "identity.json").read_text(encoding="utf-8"))
    assert set(identity) == {"name", "publisher", "publisher_display_name", "display_name"}
    assert identity["display_name"] == "WINDOLIVE AI"
    filled = [k for k in ("name", "publisher", "publisher_display_name") if identity[k].strip()]
    # All three come from one Partner Center page: all or none.
    assert len(filled) in (0, 3), filled
    if filled:
        assert identity["publisher"].startswith("CN=")
    # Without them the package says so in its name and the Store cannot take it.
    assert "test-identity" in BUILD and "NOT FOR THE STORE" in BUILD


def test_the_store_version_has_four_parts_ending_in_zero():
    assert '"@VERSION@"                = "$Version.0"' in BUILD
    # The Store refuses a version that starts with 0: the build says so.
    assert 'if ($Version.StartsWith("0."))' in BUILD
    assert r"'^\d+\.\d+\.\d+\.0$'" in CHECK


def test_the_app_runs_with_full_trust_and_asks_for_what_it_uses():
    root = _manifest()
    app = root.find("f:Applications/f:Application", NS)
    assert app is not None
    assert app.attrib == {
        "Id": "Windolive",
        "Executable": r"bin\windolive-app.exe",
        "EntryPoint": "Windows.FullTrustApplication",
    }
    caps = root.find("f:Capabilities", NS)
    assert caps is not None
    # The schema wants this order: capabilities, then device capabilities.
    assert [(c.tag.split("}")[1], c.attrib["Name"]) for c in caps] == [
        ("Capability", "internetClient"),
        ("Capability", "runFullTrust"),
        ("DeviceCapability", "microphone"),
    ]
    assert caps[1].tag == f"{{{NS['rescap']}}}Capability"
    # Windows 10 2004 and later, desktop only.
    family = root.find("f:Dependencies/f:TargetDeviceFamily", NS)
    assert family is not None and family.attrib["Name"] == "Windows.Desktop"
    assert family.attrib["MinVersion"] == "10.0.19041.0"


def test_start_with_windows_is_the_packages_startup_task():
    task = _manifest().find("f:Applications/f:Application/f:Extensions/uap5:Extension/uap5:StartupTask", NS)
    assert task is not None
    # Off until the person ticks the box in Settings.
    assert task.attrib["Enabled"] == "false"
    in_app = re.search(r'pub const STARTUP_TASK: &str = "([^"]+)";', PACKAGE_RS)
    assert in_app and in_app.group(1) == task.attrib["TaskId"]
    # The Windows check holds the two together on the built package too.
    assert "STARTUP_TASK: &str" in CHECK
    store_rs = (WIN / "src" / "win" / "store.rs").read_text(encoding="utf-8")
    for function in ("starts_with_windows", "set_starts_with_windows"):
        body = store_rs.split(f"pub fn {function}(")[1].split("\npub fn ")[0]
        assert "super::package::packaged()" in body, function


def test_the_store_copy_leaves_updates_to_the_store():
    app_rs = (WIN / "src" / "win" / "app.rs").read_text(encoding="utf-8")
    body = app_rs.split("fn start_update_checks() {")[1].split("\nfn ")[0]
    first = body.strip().splitlines()[0]
    assert first == "if super::package::packaged() {", first
    assert "update: checks are off (the Microsoft Store updates this copy)" in body
    assert r"update: checks are off \(the Microsoft Store updates this copy\)" in CHECK
    asked = app_rs.split("fn check_updates_now() {")[1].split("\nfn ")[0]
    assert asked.strip().startswith("if super::package::packaged() {")
    assert "ms-windows-store://downloadsandupdates" in app_rs


def test_the_description_is_in_english_and_arabic():
    root = _manifest()
    languages = [r.attrib["Language"] for r in root.findall("f:Resources/f:Resource", NS)]
    # The first one is the default.
    assert languages == ["en-US", "ar-SA"]
    visual = root.find("f:Applications/f:Application/uap:VisualElements", NS)
    assert visual is not None and visual.attrib["Description"] == "ms-resource:AppDescription"
    texts = {}
    for language in languages:
        resw = ET.parse(STORE / "Strings" / language / "Resources.resw").getroot()
        data = {d.attrib["name"]: d.findtext("value") for d in resw.findall("data")}
        assert set(data) == {"AppDescription"}, language
        assert data["AppDescription"] and data["AppDescription"].strip(), language
        texts[language] = data["AppDescription"]
    assert re.search(r"[\u0600-\u06FF]", texts["ar-SA"])
    assert not re.search(r"[\u0600-\u06FF]", texts["en-US"])


def test_every_picture_the_manifest_names_is_drawn_by_the_build():
    root = _manifest()
    visual = root.find("f:Applications/f:Application/uap:VisualElements", NS)
    named = [root.findtext("f:Properties/f:Logo", namespaces=NS), visual.attrib["Square150x150Logo"]]
    named.append(visual.attrib["Square44x44Logo"])
    for path in named:
        folder, _, file = path.partition("\\")
        assert folder == "Assets" and file.endswith(".png"), path
        assert f'"{file[:-4]}.scale-$Scale.png"' in BUILD, path
    assert "windolive.ico" in BUILD


def test_the_package_leaves_out_what_a_store_app_cannot_offer():
    # Only the app and the brain are copied from the staged files.
    copied = re.findall(r'Join-Path \$Stage "([^"]+)"', BUILD)
    assert sorted(copied) == ["bin\\windolive-app.exe", "brain"], copied
    assert '@("LICENSE.txt", "THIRD-PARTY-NOTICES.txt")' in BUILD
    # And the Windows check refuses a package that holds the rest.
    assert "windolive-page-bridge" in CHECK and "^browser/" in CHECK


def test_ci_builds_installs_checks_and_keeps_the_package():
    job = re.search(r"(?ms)^  msix:\n(.*?)(?=^  [\w-]+:\n|\Z)", CI)
    assert job, "no msix job in ci.yml"
    text = job.group(1)
    order = [text.index(s) for s in ("build-msi.ps1", "build-msix.ps1", "check-msix.ps1", "actions/upload-artifact@")]
    assert order == sorted(order)
    assert "timeout-minutes:" in text
    assert "if-no-files-found: error" in text
    # The check signs a copy with a certificate of its own and removes it;
    # the kept package is the unsigned one the Store signs.
    assert "New-SelfSignedCertificate" in CHECK and "Copy-Item -LiteralPath $Msix -Destination $Signed" in CHECK
    assert "TrustedPeople\\$($Trusted.Thumbprint)" in CHECK
    assert "signtool" not in BUILD.lower()
