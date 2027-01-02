---
name: test-software
description: Design and run meaningful software tests, reproduce failures, develop test first, and report exactly what passed, failed or was not tested. Use when tests or a verification are the goal.
---

# Software tests

Test behaviour that matters to a user, and report only what really ran.

## Workflow

1. Define the expected behaviour from the request and the contracts, not from the implementation.
2. Cover the intended path and the realistic failures: rejected responses, network faults, interruption, concurrent use, unsupported input, old data and the platforms that the change affects.
3. Prefer a real environment over mocks that only repeat the code. Use isolated data and temporary folders.
4. Run the checks with actual tools, and look at the real interface where there is one.
5. When something fails, find the cause before you change the test.

## Test first

For new behaviour or a bug: write the failing test, see it fail for the right reason, write the simplest code that passes, then remove duplication while the tests stay green.

## User control

Ask before you touch live data, install dependencies, change credentials, or run against an external service.

## Report

- A new test must fail without the fix. A successful build proves neither runtime nor interface behaviour.
- List what passed, failed, was skipped and was not tested, with the commands. Never count a skipped check as passed.
