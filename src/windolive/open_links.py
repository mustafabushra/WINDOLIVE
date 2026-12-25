"""URL rules for open. No DNS, network calls or application lookup."""

from __future__ import annotations

import re
from urllib.parse import unquote, urlsplit

from .tlds import TLDS

SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")
# Never infer a web address from an absolute path or an application suffix.
_DOMAIN = re.compile(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}", re.I | re.ASCII)
REFUSED = "open_scheme_refused: use an HTTP or HTTPS link or a mailto draft"
# Gmail's own compose page: it opens filled in and sends nothing.
GMAIL_COMPOSE = "https://mail.google.com/mail/?view=cm&fs=1"
INVALID = "open_invalid_url: check the address and encode spaces as %20"


def instant_link(name: str) -> str | None:
    """Recognize explicit schemes even when invalid, so the planner never retries them.

    A bare name becomes an https link only when it parses as a host whose
    top-level domain is real (IANA root zone): "budget.csv" or "Notes" stay
    names for the client to resolve as an app or folder.
    """
    host = re.split(r"[/#?]", name, maxsplit=1)[0]
    domain, _, port = host.partition(":")
    # Preserve bundle identifiers and common local names such as Notes.app.
    local = domain.lower().startswith(("com.", "org.", "net.", "io.")) and domain.count(".") >= 2
    local |= domain.lower().endswith((".app", ".exe", ".txt", ".md", ".pdf", ".docx", ".xlsx"))
    real = domain.rpartition(".")[2].lower() in TLDS
    if not local and real and _DOMAIN.fullmatch(domain) and (not port or port.isdecimal()):
        return "https://" + name
    if SCHEME.match(name):
        return name
    return None


def _readable(link: str) -> bool:
    """Nothing hidden in a link: no control character, also not an encoded
    one. The one exception is a line break in the text of a message on
    Gmail's compose page, where it only starts a new line (his choice,
    2026-12-25). In every other field and every other link it is refused."""
    if link.startswith(GMAIL_COMPOSE + "&") and "#" not in link:
        fields = link[len(GMAIL_COMPOSE) :].split("&")
        link = "&".join(re.sub("%0a", "", f, flags=re.I) if f.startswith("body=") else f for f in fields)
    return unquote(link).isprintable()


def opens_message(name: str) -> bool:
    """Gmail's compose page with whom a message is for, its subject and its
    text filled in, and nothing else. Opening it sends nothing: the person
    reads the message there and presses Send."""
    rest = name.strip().removeprefix(GMAIL_COMPOSE)
    if len(rest) == len(name.strip()) or not rest.startswith("&") or "#" in rest or link_error(name) is not None:
        return False
    keys = [field.partition("=")[0] for field in rest[1:].split("&")]
    return set(keys) <= {"to", "su", "body"} and len(keys) == len(set(keys))


def link_error(name: str) -> str | None:
    """Plain app and folder names are resolved by the client as before."""
    name = name.strip()
    if not SCHEME.match(name):
        return None
    if name.partition(":")[0].lower() not in {"http", "https", "mailto"}:
        return REFUSED
    if re.search(r'[\s\\"<>]|%(?![0-9a-fA-F]{2})', name) or not _readable(name):
        return INVALID
    try:
        url = urlsplit(name)
        if url.scheme == "mailto":
            # Only ordinary draft fields. Never allow arbitrary mail-client options.
            if name[7:].startswith("//") or "#" in name or not re.fullmatch(r"[^@/:,;?&%]+@[\w.-]+", url.path):
                return INVALID
            if url.query and any(
                field.partition("=")[0].lower() not in {"subject", "body"} or "=" not in field
                for field in url.query.split("&")
            ):
                return INVALID
        elif not url.hostname or "@" in url.netloc or "%" in url.netloc or url.port == 0 or url.netloc.endswith(":"):
            return INVALID
    except ValueError:
        return INVALID
    return None
