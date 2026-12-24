# Signing releases

CyberTux can check an Ed25519 signature on every update, with a public key that's built into the
program. Then nobody can push a fake update, not even someone who gets into the GitHub account's
release page, as long as the secret key stays secret.

It's **off** while `packaging/update-key.pub` is empty. To turn it on:

1. On your own computer, make a key:

       cybertux --new-update-key ~/cybertux-signing.key

   It prints the public key. The secret one is only in that file. Keep a copy somewhere safe: without
   it, no release can be made that existing copies of CyberTux accept.

2. On GitHub: **Settings → Secrets and variables → Actions → New repository secret**. Name it
   `CYBERTUX_SIGNING_KEY`, and paste what's in the file.

3. Put the public key in `packaging/update-key.pub` and make a release.

The release workflow signs `SHA256SUMS.txt` together with the version number, and stops if the
secret is missing or doesn't belong to the public key. From that release on, CyberTux refuses every
update that isn't signed with your key.
