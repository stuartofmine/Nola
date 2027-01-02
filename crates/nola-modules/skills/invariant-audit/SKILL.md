---
name: invariant-audit
description: Audit a system for broken invariants, split ownership and failure modes. Use for a whole subsystem; use review-code for a single change.
---

# Systemic Invariant & Boundary Audit

Do not stop at "existing tests pass" or "the main happy path works". Think critically across boundaries, ownership, and failure modes—treating the examples below as starting lenses rather than an exhaustive checklist.

## 1. Trace Backwards from Final Boundaries
- Ask: *Where does this rule, permission, or side effect actually take effect?* Start from the final wire, storage, or execution sink and trace backwards across every entry point, fallback path, and external runner.
- Question whether outcomes are truly observed end-to-end (for example, whether outbound helpers are wired into live delivery, or whether rejections and error responses surface honestly instead of succeeding silently).

## 2. Question Duplication & Ownership (SSOT)
- Whenever the same concept appears in multiple places—clients, pages, workers, or adapters—ask whether it belongs in one authoritative contract instead of drifting copies.
- Prefer letting the owning core/backend curate derived choices and defaults rather than having each consumer re-approximate them.

## 3. Look Beyond Compilation to Runtime Reality
- Passing a build or syntax check only proves the code compiles; ask what can still fail in the real runtime environment (for example, platform manifests and permissions, non-atomic partial writes, OS/device capability mismatches, or multi-axis layout edge cases).

## 4. Challenge Assumptions About External Dependencies & Trust
- Treat external APIs, formats, and identifiers as volatile: verify against current primary specs instead of memory, avoid baking volatile identifiers into durable hints, and ask what happens across trust boundaries (for example, redirects, retries, or transient network faults).

## 5. Think Through Adversarial & Concurrent Lifecycles
- Ask what breaks when things go wrong or happen at once—for example, unsupported inputs, mid-flight cancellation, concurrent follow-ups racing cleanup, partial outputs after failure, or `O(N)` scaling cliffs.

## 6. Verify Honestly in Real Environments
- Prefer real-environment verification across the target platforms actually affected. Report root causes with concrete `file:line` evidence and clearly state what was verified versus what remains unverified.
