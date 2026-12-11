---
name: webapp-testing
description: Test local web apps end-to-end via headless browser scripts, DOM checks, and console logs.
targets: both
---

# Web Application Testing

1. Start from the workspace's existing test runner (`playwright`, `cypress`, `vitest`, or curl smoke checks) and never open external non-local targets without user intent.
2. Reliable verification flow:
   - Launch the local dev server cleanly on an isolated port and wait for its readiness probe before executing tests.
   - Capture browser console errors, uncaught page exceptions, and failed HTTP (`4xx`/`5xx`) network responses on every test run.
   - Assert interactive flows (form submits, route changes, keyboard accessibility, empty/error states) against real rendered elements instead of fragile sleeps.
3. Tear down spawned background servers cleanly in a `finally` block so ports and locks are released even when a test fails.
