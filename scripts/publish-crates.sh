#!/usr/bin/env bash
#
# Publish the workspace's crates to crates.io.
#
#   publish-crates.sh --check      Fail unless there is a crates.io token.
#   publish-crates.sh <version>    Publish whichever of the crates crates.io doesn't
#                                  have at <version> yet.
#
# semantic-release (.releaserc.json) runs `--check` before it looks at the commits, so
# a release that couldn't publish stops before anything is committed, tagged or
# pushed, and `<version>` once the tag is pushed. The release workflow's manual
# publish runs `<version>` for a tag that was released without reaching crates.io.
#
# Works on the workspace in the current directory, not the one this script lives in,
# so the manual publish can run this copy against an older tag's sources.
#
# The token comes from crates.io's trusted publishing (see
# .github/workflows/release.yml and Publishing to crates.io in CONTRIBUTING.md).

set -euo pipefail

crates=(moonbase tauri-plugin-moonbase)
user_agent="moonbase-rs release (https://github.com/Moonbase-sh/moonbase-rs)"

usage() {
    echo "usage: publish-crates.sh --check | <version>" >&2
    exit 2
}

require_token() {
    if [[ -z "${CARGO_REGISTRY_TOKEN:-}" ]]; then
        echo "::error title=crates.io::No crates.io token in CARGO_REGISTRY_TOKEN, so nothing can be published (see Publishing to crates.io in CONTRIBUTING.md)"
        exit 1
    fi
}

[[ $# -eq 1 ]] || usage

if [[ "$1" == "--check" ]]; then
    require_token
    echo "publish-crates.sh: found a crates.io token"
    exit 0
fi

version="$1"
if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "publish-crates.sh: '$version' is not a version such as 0.3.0" >&2
    usage
fi

require_token

metadata="$(cargo metadata --no-deps --format-version 1)"

# Publish only what crates.io lacks, so a run that stopped between the two crates,
# or one for a version that's already out, is safe to repeat. cargo has no flag to
# skip a crate whose version is already on crates.io.
packages=()
for crate in "${crates[@]}"; do
    local_version="$(jq -r --arg name "$crate" '.packages[] | select(.name == $name) | .version' <<<"$metadata")"
    if [[ "$local_version" != "$version" ]]; then
        echo "publish-crates.sh: $crate is at '${local_version}' in $(pwd), not $version" >&2
        exit 1
    fi

    status="$(curl -sS --retry 3 -o /dev/null -w '%{http_code}' -A "$user_agent" \
        "https://crates.io/api/v1/crates/${crate}/${version}")"
    case "$status" in
        200) echo "publish-crates.sh: $crate $version is already on crates.io" ;;
        404) packages+=(-p "$crate") ;;
        *)
            echo "publish-crates.sh: couldn't tell whether $crate $version is on crates.io (HTTP $status)" >&2
            exit 1
            ;;
    esac
done

if [[ ${#packages[@]} -eq 0 ]]; then
    echo "publish-crates.sh: nothing to publish"
    exit 0
fi

# cargo publishes the core before the plugin that depends on it, and waits for each
# to reach the index. Not rebuilt here: CI's dry run builds both crates from their
# packaged sources on every pull request, on a runner with the webview libraries the
# plugin needs.
cargo publish --locked --no-verify "${packages[@]}"
