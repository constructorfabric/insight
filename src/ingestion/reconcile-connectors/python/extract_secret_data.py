#!/usr/bin/env python3
"""Extract and decode a K8s Secret's stringData or data fields to a JSON object.

Reads `kubectl get secret -o json` from stdin.
Prefers `stringData`; falls back to base64-decoded `data`.
Each value stays a string. compose_source_config.py gives it the type of the spec.

CLI:
  kubectl get secret NAME -o json | extract_secret_data.py

Stdout: JSON object (key → decoded value).
Exit:   0 always.
"""

import argparse
import base64
import binascii
import json
import sys


def main() -> int:
    p = argparse.ArgumentParser()
    p.parse_args()
    secret = json.load(sys.stdin)
    string_data = secret.get("stringData") or {}
    if string_data:
        json.dump(string_data, sys.stdout)
        return 0
    data = secret.get("data") or {}
    out = {}
    for k, v in data.items():
        try:
            out[k] = base64.b64decode(v).decode()
        except (binascii.Error, UnicodeDecodeError):
            out[k] = v
    json.dump(out, sys.stdout)
    return 0


if __name__ == "__main__":
    sys.exit(main())
