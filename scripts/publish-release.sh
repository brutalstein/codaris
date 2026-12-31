#!/usr/bin/env bash
# Run by .github/workflows/ci.yml for a version tag, so that a release is never on offer without its files.
#
#   publish-release.sh hold    <tag>                                  first: a release that somebody published on the web page has no
#                                                                     files yet, so it goes back to a draft until they are built
#   publish-release.sh publish <tag> <title> <notes file> <folder>    last, after every check: files, notes, then public
#
# A tag that was pushed without a release works too: `publish` makes the release.
set -euo pipefail

mode=${1:?hold or publish}
tag=${2:?tag}

# "<draft> <number of files>", or nothing when there is no release for the tag. Any other trouble ends the run.
state() {
  local answer
  if answer=$(gh release view "$tag" --json isDraft,assets --jq '"\(.isDraft) \(.assets | length)"' 2>&1); then
    echo "$answer"
  elif [[ $answer != *"release not found"* ]]; then
    echo "$answer" >&2
    return 1
  fi
}

case "$mode" in
hold)
  # The tag can be seen a moment before its release is.
  for _ in 1 2 3 4 5 6; do
    found=$(state)
    [ -z "$found" ] || break
    sleep "${CODARIS_RELEASE_WAIT:-5}"
  done
  case "$found" in
  "") echo "no release for $tag yet; the last step makes it" ;;
  "false 0")
    gh release edit "$tag" --draft --notes "The files of this release are being built and tested. It becomes public when every check has passed."
    echo "$tag is a draft until its files are there"
    ;;
  *) echo "$tag: draft and files are \"$found\"; left as it is" ;;
  esac
  ;;
publish)
  title=${3:?title}
  notes=${4:?notes file}
  folder=${5:?folder of files}
  files=("$folder"/*)
  [ -f "${files[0]}" ] || { echo "no files in $folder" >&2; exit 1; }
  kind=(--latest)
  case "$tag" in *-*) kind=(--prerelease) ;; esac
  found=$(state)
  if [ -z "$found" ]; then
    gh release create "$tag" --verify-tag --draft --title "$title" --notes-file "$notes"
  fi
  gh release upload "$tag" "${files[@]}" --clobber
  there=$(state)
  [ "${there#* }" = "${#files[@]}" ] || { echo "$tag has ${there#* } files, ${#files[@]} were built; left as a draft" >&2; exit 1; }
  gh release edit "$tag" --verify-tag --draft=false --title "$title" --notes-file "$notes" "${kind[@]}"
  ;;
*)
  echo "unknown mode $mode" >&2
  exit 2
  ;;
esac
