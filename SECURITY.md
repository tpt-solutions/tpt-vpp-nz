# Security Policy

tpt-vpp can change when a home battery charges and discharges, so security
problems are taken seriously. Please report them privately.

## Reporting a vulnerability

Do **not** open a public issue for a security problem.

Use GitHub's private vulnerability reporting on the repository's **Security**
tab (once the public repository exists; see todo.md, Phase 0). Include:

- the affected component (crate, adapter, endpoint),
- steps to reproduce, and the version or commit,
- the impact you expect, for example a wrong charge command or a credential leak.

We aim to acknowledge reports within 3 working days and to agree a fix and
disclosure timeline with you.

## Scope

In scope:

- commands that could be issued when they should not be (charging above price
  caps, exceeding device limits, commanding uncontrollable devices),
- credential or token exposure in logs, storage or the API,
- authentication or authorisation bypass on the orchestrator API,
- tampering with or deletion of audit records,
- supply-chain issues in tpt-vpp's own release artefacts.

Out of scope: vulnerabilities in vendor hardware or cloud services, unless
tpt-vpp's integration makes them worse.

## Supported versions

tpt-vpp is pre-alpha. Only the latest commit on `master` is supported.
