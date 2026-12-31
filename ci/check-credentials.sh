#!/usr/bin/env bash
# Checks the secrets that a release needs, without publishing anything. Runs in CI before every release.
#
# Environment: PYPI_API_TOKEN, AUR_USERNAME, AUR_EMAIL, AUR_SSH_PRIVATE_KEY
set -uo pipefail
cd "$(dirname "$0")" || exit

failed=0
error() {
    echo "::error::$1"
    failed=1
}

for name in PYPI_API_TOKEN AUR_USERNAME AUR_EMAIL AUR_SSH_PRIVATE_KEY; do
    [ -n "${!name:-}" ] || error "the secret $name is missing"
done
[ $failed = 0 ] || exit 1

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# an upload without a file: PyPI checks the token first (403) and then rejects the upload (400)
status=$(printf 'user = "__token__:%s"\n' "$PYPI_API_TOKEN" | curl -sS --config - -o "$tmp/pypi" -w '%{http_code}' \
    --form-string ':action=file_upload' --form-string protocol_version=1 --form-string metadata_version=2.1 \
    --form-string name=map2 --form-string version=2.1.1 --form-string filetype=bdist_wheel \
    --form-string pyversion=cp310 https://upload.pypi.org/legacy/)
case $status in
    400) echo "PyPI: the token is valid (this can't tell whether it may upload map2)" ;;
    401 | 403) error "PyPI rejects PYPI_API_TOKEN (HTTP $status)" ;;
    *) error "unexpected answer from PyPI (HTTP $status): $(head -c 300 "$tmp/pypi")" ;;
esac

(umask 077 && printf '%s\n' "$AUR_SSH_PRIVATE_KEY" | tr -d '\r' >"$tmp/aur")
if repos=$(ssh -i "$tmp/aur" -o IdentitiesOnly=yes -o BatchMode=yes -o UserKnownHostsFile=aur_known_hosts \
    aur@aur.archlinux.org list-repos 2>"$tmp/ssh"); then
    if grep -qw python-map2 <<<"$repos"; then
        echo "AUR: the key can push python-map2"
    else
        error "the AUR account of AUR_SSH_PRIVATE_KEY doesn't maintain python-map2"
    fi
else
    error "the AUR rejects AUR_SSH_PRIVATE_KEY: $(tail -n 1 "$tmp/ssh")"
fi

exit $failed
