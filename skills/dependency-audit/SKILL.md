---
name: dependency-audit
description: Inspect project dependency manifests and lockfiles read-only to inventory direct dependencies, version pins, licenses, and supply-chain risks.
author: Bate
---
# Dependency Audit (Read-Only)

Use this skill when the person asks a bot to inspect a project's third-party packages, version pinning, lockfile hygiene, and license inventory.

## Read-Only Guardrails

- Inspect only manifests, lockfiles, vendored license files, and build configs already present in the project.
- Never install, upgrade, remove, or build packages, and never run package-manager scripts.
- Never make network calls. If vulnerability status or upstream release history cannot be confirmed offline, state that plainly.

## Procedure

1. **Locate manifests and lockfiles**: List every dependency manifest and lockfile in the project and note whether a lockfile is present and aligned with its manifest.
2. **Inventory direct dependencies**:
   - Separate production dependencies from development or build-only dependencies.
   - Record declared version constraints and locked versions from the lockfile.
3. **Check pinning and source integrity**:
   - Flag unpinned or overly wide version ranges, floating branch references, local path overrides, or missing checksums/hashes in lockfiles.
   - Note duplicate major versions of the same package present in the dependency tree.
4. **Inventory licenses**:
   - Extract declared SPDX license expressions from local manifests, lockfiles, or vendored license notices.
   - Flag missing, ambiguous, or copyleft/restrictive licenses so the person can decide whether they fit the project's policy.

## Output Format

- **Files inspected**: Exact paths of manifests and lockfiles read.
- **Direct dependency inventory**: Compact table of name, scope (production or dev), version constraint, locked version, and license (or `not declared locally`).
- **Risks and hygiene findings**: Pinning gaps, missing lockfile hashes, duplicate major versions, or license flags, each tied to a file path.
- **Offline limits**: Brief note of checks (such as live advisory lookups) that require external data not read during this offline inspection.
