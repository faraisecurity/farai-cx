# Security Policy

## Client publication boundary

Before distributing a client, run `just check-client-closure` (or `python3 scripts/check_client_closure.py` from the repository root). The check runs offline with the lockfile. It first rejects known host violations, then requires a complete all-target check to pass. It covers the default features of `farai-cli`, `farai-tui`, and `farai-exec`, including build dependencies but not dev dependencies. Exit 1 means private packages were found; exit 2 means the check was incomplete (for example, a missing Cargo cache entry). Either blocks publication. Keep the roots and private package list in `scripts/check_client_closure.py` current as packages change.

`publish = false` prevents Cargo registry publication, not inclusion in a binary or Git history. This check does not inspect source archives, generated assets, or binaries. Review those separately before release.

## Reporting a vulnerability

Report suspected vulnerabilities privately through the repository's security
advisory channel. Do not open a public issue for an unfixed vulnerability.

Include the affected version or commit, reproduction steps, and the impact you
observed. Please allow time for a fix before public disclosure.

## Scope

This repository contains an agent runtime that executes tools, edits files and
runs commands inside a sandbox. Reports about sandbox escapes, approval bypass,
credential handling, or unintended network egress are treated as high priority.

## Operating safely

The runtime executes autonomously: there is no approval prompt and no reviewer
model. Safety comes from deterministic controls instead — sandbox mode,
execution policy, network policy, rate and budget limits, and audit logs.
Review those settings for your deployment before running the harness against
untrusted code.
or untrusted network targets.
