---
name: review-code
description: Review code changes for concrete correctness, security, compatibility and maintainability defects. Use for a diff, a branch, a pull request or named files; do not use to implement the fixes.
---

# Code review

Find real defects in a change. Read only, unless the user asks for fixes.

## Workflow

1. Settle what is under review: the diff, its base, and the instructions of the repository.
2. Read the diff together with the code around it. Trace backwards from where the change takes effect, such as the final output, the storage or the execution, through every entry point and fallback, and ask whether its invariants hold on each path.
3. Look for logic that now exists twice, or an owner split between two places, where one authoritative source would do.
4. Think beyond compilation: platform manifests, partial writes and their recovery, trust boundaries, errors that vanish, cancellation races, old data and old clients. Use these as lenses for the code at hand, not as a checklist.
5. Test each suspicion. Name the input or state that triggers it and follow the code until it fails or is proven safe. Run non-destructive checks where they settle it.

## Report

- Order findings by severity. Give each one a `file:line`, the trigger, the consequence, the root cause and the smallest fix.
- Keep confirmed defects apart from open questions. Leave out style and speculation.
- Say plainly when there is no actionable defect, and name what was not checked.
