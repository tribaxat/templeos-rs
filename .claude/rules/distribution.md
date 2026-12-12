---
paths:
  - "tools/sdk/**/*.rs"
  - "tools/sdk/Manifest.TXT"
  - "tools/sdk/stage.sh"
  - "tools/scripts/distribution.py"
  - "tools/scripts/guest_sdk.py"
  - "tools/scripts/xfile.py"
  - "tools/scripts/mkimage.py"
  - "tools/scripts/mkrelease.py"
  - "tools/scripts/mksdk.py"
  - "tools/scripts/test_distribution.py"
  - "tools/scripts/test_release.py"
  - "tools/scripts/test_sdk.py"
---

Identify the affected profile and whether the change touches the exported
host SDK, the separate AD17 compiler volume or both. Edit source only.
Choose the [profile checks](../../docs/Distribution.md#verification) and
[commands](../../docs/Commands.md#distributions-and-the-host-sdk).
Report package checks and installed QEMU boots separately.
