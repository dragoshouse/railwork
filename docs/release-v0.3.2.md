# Railwork v0.3.2

This maintenance release addresses a D1 acknowledgement bug in the existing six ABI modes. It does not introduce the enterprise ABI or change the runtime architecture.

- An absent, incomplete or non-boolean provider acknowledgement is no longer reported as successful execution. Railwork preserves the existing `OutcomeUnknown` error contract and does not retry the SQL automatically.
- An acknowledged execution whose results cannot be encoded still returns `ResultUnavailable`. If an operation may already have committed, reconcile from application-owned state (for example, an idempotency receipt) before retrying. This release does not add a receipt API.
- The `rails-api-full` workerd fixture uses Rack. Passing its checks does not establish that a full Rails boot from its lockfile is supported.

Cloudflare Workers remains the primary target; no change to other emitters or to deployment is implied.
