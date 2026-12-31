#!/usr/bin/env bash
# Installs the built Audio Units and runs Apple's validation on both.
set -euo pipefail
folder="$HOME/Library/Audio/Plug-Ins/Components"
mkdir -p "$folder"
rm -rf "$folder/Array.component"
cp -R target/bundled/Array.component "$folder/"
# It keeps a list of components, and would not see the new one.
killall -9 AudioComponentRegistrar || true
for unit in "aufx Arry" "aumf ArrM"; do
  # shellcheck disable=SC2086
  auval -strict -v $unit Zrsz | tee target/auval.log
  grep -q "AU VALIDATION SUCCEEDED" target/auval.log
done
