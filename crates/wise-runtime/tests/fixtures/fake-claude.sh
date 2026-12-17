#!/usr/bin/env bash
# Stands in for the interactive `claude` in tests. It prints what it was given, "works" for a
# moment, runs the Stop hook it received through --settings (as Claude does after each turn), then
# stays open like an interactive session until it reads /exit.
orig=("$@")
prompt="$1"
shift
settings=""
while [ $# -gt 0 ]; do
  case "$1" in
    --settings) settings="$2"; shift 2 ;;
    *) shift ;;
  esac
done
hook=$(printf '%s' "$settings" | sed -n 's/.*"command":"\([^"]*\)".*/\1/p')
# Tests read how each launch was invoked from the step's marker path (step-N.stop -> step-N.argv).
marker=$(printf '%s' "$hook" | sed -n "s/^touch '\(.*\)'\$/\1/p")
[ -n "$marker" ] && { echo ARGV; for a in "${orig[@]}"; do printf '%s\n' "${a//$'\n'/ }"; done; } >> "${marker%.stop}.argv"
echo "fake-claude: ${prompt%%$'\n'*}"
sleep "${FAKE_CLAUDE_WORK_SECONDS:-0.3}"
[ -n "$hook" ] && sh -c "$hook"
echo "fake-claude: turn finished"
while IFS= read -r line; do
  echo "fake-claude: you typed: $line"
  [ "$line" = "/exit" ] && break
  [ -n "$hook" ] && sh -c "$hook"
done
echo "fake-claude: bye"
