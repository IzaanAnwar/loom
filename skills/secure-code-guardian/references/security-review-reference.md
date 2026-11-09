# Security Review Reference

Use this reference for language-agnostic secure code review and hardening.

## Primary Sources

- OWASP Top 10:2025: https://owasp.org/Top10/2025/
- OWASP Cheat Sheet Series: https://owasp.org/www-project-cheat-sheets/
- OWASP Secure Code Review Cheat Sheet: https://cheatsheetseries.owasp.org/cheatsheets/Secure_Code_Review_Cheat_Sheet.html

The latest public OWASP Top 10 release is the 2025 edition. Use it as the current high-level risk map, then apply the more specific cheat sheets for concrete mitigations.

## Baseline Review Flow

1. Map architecture, entry points, trust boundaries, secrets, dependencies, and data flows.
2. Identify privileged actions, admin paths, background jobs, file handling, and third-party integrations.
3. Trace attacker-controlled input from entry to sink.
4. Confirm controls at each boundary: validation, authentication, authorization, encoding, rate limits, and logging.
5. Verify failure behavior: exceptions, retries, cleanup, rollback, and alerting.

## Priority Attack Classes

- Broken access control
- Security misconfiguration
- Software supply chain failures
- Cryptographic failures
- Injection
- Insecure design
- Authentication failures
- Software or data integrity failures
- Security logging and alerting failures
- Mishandling of exceptional conditions

## Review Questions

### Access Control

- Can an authenticated but low-privilege user reach admin or cross-tenant data paths?
- Are authorization checks enforced server-side on every protected action?
- Are object identifiers guessable or usable without ownership checks?

### Input and Execution

- Is untrusted input parsed, interpreted, or executed by SQL, shell, templates, regex, serializers, or file APIs?
- Are path traversal and file upload controls present where files are accepted or generated?
- Are output encoders matched to the rendering or execution context?

### Secrets and Sensitive Data

- Do logs, traces, metrics, or errors expose tokens, credentials, keys, or personal data?
- Are secrets loaded from managed configuration instead of source or plain env dumps?
- Is encryption delegated to well-vetted libraries and platform services?

### Supply Chain and Configuration

- Are dependencies pinned, scanned, and updated with intent?
- Are debug modes, permissive CORS, default credentials, unsafe serializers, or test endpoints exposed in production?
- Are production configs validated at startup rather than silently defaulted?

### Error Handling and Auditing

- Can an attacker trigger verbose error output that reveals internals?
- Are privileged or security-relevant actions logged with actor, target, result, and trace identifiers?
- Are failures observable without leaking implementation details to the client?

## Hardening Defaults

- Prefer allowlists over blocklists.
- Prefer least privilege over convenience.
- Prefer safe framework primitives over handwritten parsers and security controls.
- Prefer explicit configuration over implicit insecure defaults.
- Prefer small blast radius over centralized broad trust.
