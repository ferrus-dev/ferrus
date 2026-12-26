# Distributed indexing

The rules for changing `src/distributed/`. The normative contract is
[Distributed indexing architecture](../repository_graph/distributed-indexing-architecture.md).

## Data-plane boundary

`src/distributed/` defines optional vendor-neutral remote identity, protocol, consistency,
authorization, retention, deletion, and worker-isolation contracts.

- Local graph, memory, HQ, task, and run paths must not depend on these types or initialize network or
  cloud clients.
- Every remote adapter operation is opt-in, explicitly tenant and project scoped, authorized before
  lookup, version checked, and snapshot or revision pinned.
- Graph and memory jobs, and their compare-and-set publication pointers, remain independent.

## Packaging and coordination

- Remote packaging runs only after local repository and memory policy enforcement.
- Store source and manifest objects under an explicit tenant and project scope, with authenticated
  encryption, quotas, digest verification, and no cross-tenant reuse.
- The Phase 5 prototype accepts clean canonical repository snapshots only. Task overlays and dirty
  worktrees remain local.
- Coordinator persistence must use its own versioned database, never orchestration or local graph and
  memory sidecars.
- Job effects are at-least-once. They require semantic idempotency keys, renewable generation leases,
  bounded attempts, typed failure codes, cancellation guards, and transactional reclaim.

## Workers

Remote extraction consumes only validated tenant-scoped immutable manifest and object references.

- Keep the worker stateless and free of repository filesystem, process execution, and unrestricted
  network APIs.
- Reuse the shipped deterministic graph and memory extractors under server-side input, parser,
  duration, fact, diagnostic, batch, and output caps.
- Check the durable worker ID and lease generation before source reads and every fact-batch write.
- Persist partial output only through the encrypted unpublished fact-batch port. Repeated attempts must
  produce the same sequence and batch identities, and ordinary queries must never see partial batches.
- OS or container adapters must enforce the secure-only sandbox declaration, including CPU, memory,
  ephemeral filesystem, short-lived credentials, and allowlisted egress.
- Memory jobs may resolve explicit repository evidence only against an immutable graph snapshot pinned
  in the job input. Keep the resulting repository link set independently identified and stored; the
  selected graph snapshot must not become an input to `memory_revision_id`. Federated reads may use only
  the link set matching their exact memory revision and graph snapshot pair.

## Publication

Keep immutable remote graph and memory records, and the publication ports, vendor-neutral.

- The SQLite prototype shares the exact coordinator control-plane database, so one transaction can
  revalidate job kind and scope, cancellation, worker lease generation, complete fact coverage,
  immutable insertion, pointer CAS, and job completion.
- Store graph and memory facts under separate tenant and project namespaces, with authenticated
  encryption and hard quotas.
- Compare the expected pointer before a same-target no-op, never let a stale publisher replace the
  winner, and update only one domain pointer per publication.
- Compose federated refs from the two immutable targets without adding a third mutable pointer.
- Unpublished batches and unreferenced immutable losers are not ordinary query results.

## APIs

Keep build control and snapshot query contracts transport-neutral.

- A network adapter must authenticate first and construct the server-owned `AuthorizationContext`.
  Request bodies must never select their own credential class or permissions.
- Authorize scope and operation before protocol validation or any job, pointer, snapshot, revision,
  manifest, or object lookup. Query-agent credentials are read-only.
- Resolve mutable view selectors once, return the immutable target, and bind pagination cursors to that
  target plus the effective query shape and depth.
- Clamp all client budgets with independent service limits, interrupt storage scans at the effective
  deadline, and return a terminal error when one result cannot fit.
- Source snippets require separate verified-content authority, and must match the completed job's
  immutable manifest descriptor before the encrypted object store is read.
- Do not initialize a remote transport from local Ferrus paths.

## Maintenance and deletion

- Authorize deletion before validation or lookup, key retries by exact target and retention coverage,
  and persist bounded progress between independent stores.
- Full project deletion must remove uploaded objects, unpublished batches, published graph and memory
  data and pointers, jobs, caches, and prior audits, without affecting an identical object in another
  tenant.
- Write a new completion audit only after the covered purge. Audit records may contain only canonical
  IDs, enum codes, counters, and timestamps.
- Repository deletion must preserve project memory and shared project-scoped source objects. Fail
  repository `uploaded_source` coverage closed until a complete ownership and refcount index makes it
  safe.
- Keep every step idempotent, so failed cross-store deletion can resume without inventing stronger
  atomicity than the adapter provides.
