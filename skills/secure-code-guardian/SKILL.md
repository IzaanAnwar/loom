---
name: secure-code-guardian
description: Review, design, harden, and refactor code for secure-by-default behavior across languages and frameworks. Use when Claude is asked to prevent common attack classes, reduce exploitability, enforce secure coding practices, catch resource or memory leak patterns, tighten auth and secrets handling, improve defensive error handling, or raise code quality for production systems.
---

# Secure Code Guardian

## Overview

Use this skill to apply practical security and resilience guardrails before code is merged or shipped. Focus on exploit prevention, safe defaults, resource safety, dependency risk, and operationally useful code quality rather than checkbox compliance language.

## Working Mode

Follow this sequence:

1. Identify trust boundaries, attacker-controlled inputs, sensitive assets, privileged operations, and external dependencies.
2. Classify the change by attack surface: input handling, auth, secrets, data access, file or network access, background work, configuration, and supply chain.
3. Review for the highest-risk failure modes first: broken access control, injection, unsafe deserialization, insecure defaults, resource exhaustion, and sensitive data exposure.
4. Harden the implementation with validation, least privilege, bounded resource use, safe error handling, and secure logging.
5. Verify with tests, static analysis, and dependency scanning where available.

## Core Rules

- Deny by default. Require explicit allow rules for access, capabilities, and network reachability.
- Validate input on the server side at the boundary closest to entry. Prefer allowlists, length limits, and type-safe parsing.
- Use parameterized queries, safe encoders, and structured APIs instead of string concatenation for SQL, shell, HTML, JSON, XML, or template construction.
- Treat all external data as untrusted, including headers, cookies, files, message queues, and data from internal services.
- Keep secrets out of source, logs, client responses, and crash output. Use secret stores and short-lived credentials where possible.
- Use approved cryptographic libraries and platform primitives. Do not invent custom crypto or token formats.
- Fail safely. Error handling must avoid information leakage while preserving enough context for operators and reviewers.
- Bound memory, CPU, disk, queue depth, file descriptors, connections, retries, and request size. Unbounded work is both a reliability and security defect.
- Release resources deterministically: files, sockets, database handles, locks, goroutines, threads, timers, and subscriptions.
- Minimize blast radius with least privilege, process isolation, segmentation, and narrow service accounts.

## Security Review Priorities

Review in this order:

1. Access control: authorization gaps, tenant isolation failures, privilege escalation paths.
2. Input handling: injection, traversal, unsafe parsing, deserialization, template or command execution.
3. Secret and data handling: plaintext secrets, weak crypto usage, sensitive logging, insecure storage.
4. Resource safety: memory leaks, descriptor leaks, queue growth, goroutine or thread leaks, retry storms, deadlocks.
5. Supply chain and config: vulnerable dependencies, debug endpoints, insecure defaults, missing hardening flags.
6. Detection and response: missing audit events, weak logging, no traceability for privileged actions.

## Resource-Safety Rules

- Ensure every allocation, open handle, spawned worker, subscription, timer, and lock has a clear owner and release path.
- Check all error exits for leaked resources and partial-state cleanup bugs.
- Use timeouts, cancellation, and bounded retries for remote calls and background tasks.
- Avoid unbounded caches, maps, slices, queues, buffers, and recursive structures fed by attacker-controlled input.
- Treat denial-of-service risk as a first-class security issue, not just a performance problem.

## Output Expectations

When using this skill for a review or implementation:

- Call out findings in severity order with the concrete exploit or failure mode.
- Recommend the smallest safe fix that removes the risk.
- Note residual risk when a full fix is out of scope.
- Prefer actionable code and architecture changes over generic policy statements.

## References

- Read [security-review-reference.md](references/security-review-reference.md) for the baseline review flow and the specific attack classes to inspect.
- Read [resource-safety-reference.md](references/resource-safety-reference.md) for leak, exhaustion, lifecycle, and cleanup guidance.
