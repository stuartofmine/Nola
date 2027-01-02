---
name: debugging
description: Find the root cause of a failure with a minimal reproduction before patching. Use for errors, crashes, flaky behaviour and wrong results.
---

1. Reproduce the failure deterministically in a realistic environment rather than assuming mocks match runtime behavior.
2. Question assumptions across layers—inspect actual runtime evidence (logs, wire exchanges, persisted state, environment config) instead of trusting surface symptoms.
3. Fix the underlying systemic root cause rather than patching downstream symptoms, verify both normal and failure/interrupted paths, and add a regression test.
