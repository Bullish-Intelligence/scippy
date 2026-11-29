---
title: Result status
description: Interpret completeness flags, diagnostics, and index exit codes.
weight: 20
---

## Completeness

`input_complete` is true when the run loses no input and reports no error diagnostics.
`analysis_exact` is true when no reference search stops at a configured limit.
These values are independent.

## Exit codes

|Code|Meaning|
|---|---|
|`0`|The run completed with complete input and exact analysis.|
|`1`|The run failed. This includes a strict run with lost input.|
|`2`|The command line has a usage error.|
|`3`|The run finished, but input was lost or analysis was bounded.|

## File statuses

The metalayer manifest records files as `indexed`, `skipped`, `failed`, or `shadowed`.
Diagnostics explain input that has no file row, such as invalid paths.
Use `scippy index --json` to read structured run details.
