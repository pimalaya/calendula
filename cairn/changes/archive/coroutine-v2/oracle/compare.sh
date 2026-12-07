#!/usr/bin/env bash
# Compares two normalized runs, case by case, and the responder's
# request logs: prints a unified diff, empty when they agree.
#
#   compare.sh OUTDIR_A OUTDIR_B

set -u
diff -ru "$1/norm" "$2/norm"
