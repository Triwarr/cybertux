# Signed releases

Since 0.10.1, CyberTux only installs an update that's signed with the key of its maker (Ed25519). The
public key is in `packaging/update-key.pub` and is built into the program. The secret key is only with
the maker, and as the secret `CYBERTUX_SIGNING_KEY` in this repository's settings on GitHub.

The release workflow signs `SHA256SUMS.txt` together with the version number, and publishes the
signature as `SHA256SUMS.txt.sig`. It stops before anything is published when the secret is missing
or doesn't belong to the public key.

**What it protects against:** files on the release page, or on their way to you, that were changed or
replaced; and an old release that's passed off as a new one.

**What it doesn't:** someone who can change this repository or its workflows can have a release signed.
So the GitHub account needs two-factor authentication.

## Check a download yourself

    printf 'CyberTux %s\n' 0.10.1 | cat - SHA256SUMS.txt > signed.txt
    base64 -d SHA256SUMS.txt.sig > signature.bin
    (printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'; base64 -d update-key.pub) > key.der
    openssl pkeyutl -verify -pubin -keyform DER -inkey key.der -rawin -in signed.txt -sigfile signature.bin
    sha256sum -c --ignore-missing SHA256SUMS.txt

## A new key

Copies of CyberTux only accept the key they were built with. So the first release with a new public key
still has to be signed with the **old** secret key:

1. Make a key: `cybertux --new-update-key ~/cybertux-signing-2.key`. Keep that file safe, and never
   share it. The public key is printed, and is in the file ending in `.pub`.
2. Publish a release with the new public key in `packaging/update-key.pub`, signed by hand with the old
   key. (The workflow refuses a secret that doesn't belong to the public key.)
3. After that, put the new secret key into `CYBERTUX_SIGNING_KEY`.

When the old key is lost, that isn't possible: then everybody has to install the new version by hand.
