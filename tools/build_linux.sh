#!/usr/bin/env bash
# Build corpus items for Linux x86-64. See --help.
exec "$(dirname "$0")/build_corpus.sh" linux "$@"
