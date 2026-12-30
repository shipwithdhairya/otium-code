# Releasing Otium Code

`python scripts/release.py` makes `release/Otium-Code-Setup.exe`, without your folder names in it, and checks everything for
private data. Raise the version first, then upload the installer to a new [release](https://github.com/shipwithdhairya/otium-code/releases/new) under that exact name: the
README's download link points to the newest one.

GitHub can build it too: *Actions*, *Installer*, *Run workflow*. Download the result, try `otium-code.exe` from it, and upload
`Otium-Code-Setup.exe` and `SHA256.txt` to the release yourself.

That installer is unsigned and doesn't update itself. Both can be added:

## Once

1. **Code-signing certificate.** Without one, Windows SmartScreen warns everyone who installs it. Buy an OV or EV certificate, or use
   Azure Trusted Signing. Install it on the build PC.
2. **Update key.** Run `npx tauri signer generate -w %USERPROFILE%\.tauri\agentdeck.key`. Keep the file and its password safe
   and backed up: if they are lost, installed copies can never be updated again. It must never be in git.
3. **A place for updates.** Any https address that serves two files: `latest.json` and the installer.

## Every release

1. Raise the version in `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`.
2. Copy `src-tauri/release.example.json` to `src-tauri/release.json` (ignored by git) and fill in the certificate's thumbprint.
3. In PowerShell:

   ```powershell
   $env:AGENTDECK_UPDATE_URL = 'https://updates.example.com/latest.json'
   $env:AGENTDECK_UPDATE_KEY = (Get-Content "$env:USERPROFILE\.tauri\agentdeck.key.pub" -Raw).Trim()
   $env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.tauri\agentdeck.key"
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '…'
   npx tauri build --config src-tauri/release.json
   ```

   Never build a release for others with `--features personal`.
4. Upload the `-setup.exe`, then `latest.json`:

   ```json
   {
     "version": "0.5.0",
     "notes": "What changed",
     "pub_date": "2026-12-24T09:00:00Z",
     "platforms": { "windows-x86_64": { "signature": "<contents of the .exe.sig file>", "url": "https://updates.example.com/Otium Code_0.5.0_x64-setup.exe" } }
   }
   ```

5. Install the previous version on a clean Windows account and update it from Settings before announcing it.

The app checks the address every 6 hours, refuses an update that isn't signed with your key, makes a backup, and won't
install while an agent is working.
