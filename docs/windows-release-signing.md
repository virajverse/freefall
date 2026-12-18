# Windows release signing

The Windows release workflow builds and installs the MSI on a Windows runner.
For a tag release or a manual run with `publish_release` enabled, it also signs
the two Freefall executables, rebuilds and signs the MSI, and signs the update
manifest. A missing or invalid credential stops publication. Pull requests and
ordinary branch builds produce unsigned artifacts for verification only.

## Configure the release owner’s keys

1. Provision a Windows code signing certificate and its private key through
   your organization’s certificate process. This workflow accepts a password
   protected, exportable PFX. If your certificate requires a hardware or cloud
   signing service, adapt `sign-release.ps1` to that service before publishing.
2. Generate an Ed25519 update key in your secure key management environment.
   Add its **raw 32-byte public key**, base64 encoded, to
   `src/freefall/update_keys.json` as an entry with `id` and `ed25519` fields.
   Commit the public key before building the release. Keep the private seed in
   your secret manager.
3. Configure these GitHub Actions secrets for the repository:
   - `FREEFALL_WINDOWS_PFX_BASE64`: base64 of the PFX file.
   - `FREEFALL_WINDOWS_PFX_PASSWORD`: the PFX password.
   - `FREEFALL_UPDATE_ED25519_PRIVATE_KEY`: base64 of the raw 32-byte Ed25519
     private seed corresponding to the committed public key.
4. Restrict release tag creation and access to these secrets. The repository
   name must match `FEED_REPO` in `src/freefall/update.py`. The release tag
   must be `v` plus the version in `pyproject.toml` and point to the built
   commit.

The release job verifies the certificate and timestamp using SignTool, checks
the manifest signature against the public keys inside the bundled brain, and
installs and removes the signed MSI before publishing. The updater also checks
the MSI hash and Authenticode publisher before launching Windows Installer.
The first release containing a trusted update key must be installed manually
by users of builds without a key. For key rotation, ship the new public key in
a release signed with the old key before switching the signing secret.

Do not commit private keys, PFX files, or passwords. Keep a recovery copy of
the update key in your organization’s secure storage.
