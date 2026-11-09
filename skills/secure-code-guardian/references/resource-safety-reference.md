# Resource Safety Reference

Use this reference when code may leak memory, handles, workers, or other finite resources, or when attackers can force expensive work.

## Primary Sources

- CWE-404 Improper Resource Shutdown or Release: https://cwe.mitre.org/data/definitions/404.html
- CWE-772 Missing Release of Resource after Effective Lifetime: https://cwe.mitre.org/data/definitions/772.html

These weaknesses matter for both security and reliability because resource leaks and unbounded consumption can cause denial of service, degraded isolation, and unstable recovery behavior.

## What to Check

- Memory that grows without upper bounds
- File descriptors, sockets, cursors, and subscriptions that are opened but not closed
- Goroutines, threads, workers, timers, and background loops that outlive their owner
- Locks, semaphores, and transactions that can remain held on error paths
- Retries, backoffs, and queues that amplify load during dependency failure
- Parsing or decompression paths that can expand attacker input into excessive memory or CPU use

## Review Heuristics

- Every spawned unit of work must have a stop condition.
- Every opened resource must have a normal close path and an error-path close path.
- Every cache or queue should have size and lifetime limits.
- Every external call should have timeout and cancellation semantics.
- Every retry should have a cap, backoff, and idempotency story.

## Common Fix Patterns

- Add `defer` or equivalent cleanup immediately after successful acquisition when language semantics support it.
- Thread cancellation signals through background work and child tasks.
- Bound collections and request sizes before parsing large payloads.
- Reject or chunk expensive uploads, downloads, and batch jobs.
- Replace recursive or quadratic work on attacker input with linear, bounded alternatives.
- Close partial allocations during constructor or startup failures.

## Review Output

When you find a resource-safety issue, describe:

1. The resource being exhausted or leaked
2. The trigger path or attacker-controlled lever
3. The operational impact
4. The minimal safe remediation
