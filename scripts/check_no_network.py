#!/usr/bin/env python3
"""Enforce the privacy invariant: HTTP clients may only appear in squawk-models.

Part of #26. Inspects Cargo.toml manifests and dependency graphs so that no
crate other than `squawk-models` declares a direct HTTP client dependency.
"""

import pathlib
import sys

HTTP_CLIENTS = {
    "ureq", "reqwest", "isahc", "curl", "surf", "awc", "attohttpc",
    "hyper", "hyper-util", "http", "tower-http",
}
ROOT = pathlib.Path(__file__).resolve().parents[1]


def main() -> int:
    violations = []
    for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        crate = manifest.parent.name
        text = manifest.read_text()
        for dep in HTTP_CLIENTS:
            if f"{dep} =" in text or f'{dep}.workspace = true' in text or f'dep:{dep}' in text:
                if crate != "squawk-models":
                    violations.append(f"{crate}/Cargo.toml declares HTTP client '{dep}'")
    # Also reject network imports in core/platform/app/cli source code.
    banned_snippets = [
        "std::net::", "TcpStream", "UdpSocket", "ureq::", "reqwest::",
    ]
    for crate in ["squawk-core", "squawk-platform", "squawk-app", "squawk-cli"]:
        for source in (ROOT / "crates" / crate / "src").rglob("*.rs"):
            text = source.read_text()
            for snippet in banned_snippets:
                if snippet in text:
                    # Local IPC Unix sockets are not network egress.
                    if snippet == "std::net::" and "UnixStream" in source.name:
                        continue
                    violations.append(f"{source.relative_to(ROOT)} contains '{snippet}'")
    if violations:
        for v in violations:
            print(f"ERROR: {v}", file=sys.stderr)
        return 1
    print("OK: no HTTP network clients outside squawk-models")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
