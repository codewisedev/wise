#!/usr/bin/env bash
# Stands in for `coderabbit review --agent` in tests: the same one-JSON-object-per-line stream
# (heartbeats, a finding or two, a complete event), without contacting the service.
echo '{"type":"review_context","workingDirectory":"/work"}'
echo '{"type":"heartbeat"}'
echo '{"type":"finding","severity":"minor","fileName":"src/b.rs","title":"Rename the helper","comment":"Use a name that says what it returns.","startLine":3,"endLine":3}'
echo '{"type":"heartbeat"}'
echo '{"type":"finding","severity":"critical","fileName":"src/a.rs","title":"Unchecked None","comment":"This unwrap panics when the list is empty.","codegenInstructions":"Return early when the list is empty.","startLine":10,"endLine":12}'
echo '{"type":"complete","reused":false}'
