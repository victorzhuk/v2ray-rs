#!/usr/bin/env python3
"""Seed a full, schema-exact profile for the qualification harness.

Writes settings.toml and subscriptions.json into an XDG tree. The shape follows
crates/core/src/models/settings.rs (AppSettings) and
crates/core/src/models/subscription.rs (Subscription) as of the current schema
version 1, so the application must not log
"corrupt config file, using defaults".

Usage: fixture.sh [--home DIR] [--language english|russian] [--appearance light|dark|system]
Env fallbacks: FIXTURE_HOME, FIXTURE_LANGUAGE, FIXTURE_APPEARANCE.
"""

import argparse
import json
import os
import pathlib
import sys
import uuid

NAMESPACE = uuid.UUID("6ba7b810-9dad-11d1-80b4-00c04fd430c8")

SOURCES = 100
NODES_PER_SOURCE = 100  # design.md: 100 sources x 100 nodes


def det_uuid(*parts: str) -> str:
    return str(uuid.uuid5(NAMESPACE, ":".join(parts)))


def settings_toml(language: str, appearance: str) -> str:
    return f"""\
version = 1
socks_port = 1080
http_port = 1081
listen_address = "127.0.0.1"
idle_timeout_secs = 600
ws_heartbeat_secs = 0
tcp_keepalive_secs = 30
auto_resolve_strategy = "list-order"
auto_update_subscriptions = false
subscription_update_interval_secs = 86400
auto_update_geodata = false
geodata_update_interval_secs = 604800
language = "{language}"
minimize_to_tray = true
notifications_enabled = true
onboarding_complete = true

[backend]
backend_type = "xray"

[real_delay]
enabled = true
test_url = "https://www.gstatic.com/generate_204"
timeout_ms = 5000
use_for_lowest_latency = false

[health_check]
enabled = true
failover = false

[logging]
backend_level = "warning"
connection_log = false

[appearance]
theme_mode = "{appearance}"
"""


def subscriptions_json() -> list[dict]:
    subs = []
    for s in range(1, SOURCES + 1):
        sid = det_uuid("source", str(s))
        nodes = []
        for n in range(1, NODES_PER_SOURCE + 1):
            remark = f"shared-{n % 5}" if n % 2 == 0 else f"src{s:03d}-node{n:03d}"
            nodes.append(
                {
                    "id": det_uuid("node", str(s), str(n)),
                    "enabled": True,
                    "node": {
                        "protocol": "vless",
                        "address": "127.0.0.1",
                        "port": 10000 + n,
                        "uuid": det_uuid("cred", str(s), str(n)),
                        "encryption": "none",
                        "transport": {"type": "tcp"},
                        "remark": remark,
                    },
                }
            )
        subs.append(
            {
                "id": sid,
                "name": f"Fixture Source {s:03d}",
                "source": {"type": "file", "path": f"fixtures/source-{s:03d}.txt"},
                "nodes": nodes,
                "enabled": True,
                "use_imported_profile": False,
            }
        )
    return subs


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--home", default=os.environ.get("FIXTURE_HOME"))
    ap.add_argument("--language", default=os.environ.get("FIXTURE_LANGUAGE", "english"),
                    choices=["english", "russian"])
    ap.add_argument("--appearance", default=os.environ.get("FIXTURE_APPEARANCE", "system"),
                    choices=["light", "dark", "system"])
    args = ap.parse_args()
    if not args.home:
        print("fixture: no home given (pass --home or set FIXTURE_HOME)", file=sys.stderr)
        return 2

    home = pathlib.Path(args.home)
    config = home / "config" / "v2ray-rs-dev"
    data = home / "data" / "v2ray-rs-dev"
    config.mkdir(parents=True, exist_ok=True)
    data.mkdir(parents=True, exist_ok=True)

    toml = config / "settings.toml"
    toml.write_text(settings_toml(args.language, args.appearance), encoding="utf-8")
    subs = data / "subscriptions.json"
    subs.write_text(json.dumps(subscriptions_json(), separators=(",", ":")), encoding="utf-8")

    count = SOURCES * NODES_PER_SOURCE
    print(f"fixture: wrote {toml} and {subs} ({SOURCES} sources, {count} nodes, "
          f"language={args.language}, appearance={args.appearance})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
