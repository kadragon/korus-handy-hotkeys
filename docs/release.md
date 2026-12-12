# Windows releases

Stable version tags use the exact Cargo version with a `v` prefix. The Windows workflow builds the x64 application, packages it with NSIS and signs its manifest before the publish job receives the assets. The publish job generates the GitHub release notes and attaches these three files.

- `KorusHandyHotkeys-Setup-x64.exe`
- `update.json`
- `update.json.sig`

Set `KORUS_UPDATE_SIGNING_KEY` as a repository Actions secret containing the 32-byte Ed25519 seed in hexadecimal. Set the corresponding 32-byte public key as the `KORUS_UPDATE_PUBLIC_KEY` Actions variable. The signer checks that the two keys match. The detached signature contains 64 raw bytes and covers the exact manifest bytes. The manifest includes the stable version, platform, installer filename, byte count and SHA-256 digest.

The installer uses the current user's Local AppData Programs directory and adds a Start menu entry and a per-user uninstall entry. Sign-in remains opt-in through the tray. Exit the tray before installing a replacement. Upgrading or uninstalling preserves the settings directory under Local AppData.

To compile a local package, build the Windows x64 executable, then run the packaging script with its version, path and a destination directory.

```powershell
./scripts/package-windows.ps1 -Version 0.6.0 -Executable <built-exe> -OutputDirectory <package-directory>
```

Use `-MakeNsis` to supply a portable NSIS compiler path. The Rust tests verify signature and installer validation against synthetic artifacts.
