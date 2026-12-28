# Incremental Refresh & Native Watcher Safety Contract

Codaris separates **event-driven hints** (`codaris-watch`) from **transactional index updates** (`codaris-index`):

- **`synchronize`**: Full workspace reconciliation. Runs on startup, after watcher overflow or uncertain events (creations, renames, deletions, `.git`/`.gitignore` changes), and every 120 seconds as a safety net. Applies all ignore, size (512 KiB), count (100,000 files), cloud-placeholder, and secret-filename policies.
- **`refresh_known_paths`**: Transactional, targeted content and symbol refresh strictly for paths *already admitted* by `synchronize`. Unknown paths are never admitted here (they are counted and trigger a full reconciliation) so arbitrary events cannot bypass ignore or secret filters.
- **Cross-platform native watching (`codaris-watch`)**:
  - **Windows**: `ReadDirectoryChangesW` recursive watch.
  - **macOS**: `FSEvents` recursive watch.
  - **Linux**: `inotify` non-recursive directory watches skipping excluded trees (`target`, `node_modules`, `.venv`, etc.) and capped at 4,096 directory descriptors, automatically falling back to verified full scans if watch limits are exceeded.
- **Read-time hash verification**: Every hit served by search, symbol lookup, context, trace, investigate, or architecture re-verifies the live file's BLAKE3 digest before returning source lines. Stale entries are counted and discarded, never returned.
- **No silent corruption**: Invalid batches roll back atomically. Unreadable/locked files are handled conservatively (transient save locks retain index rows without serving unverified snippets; revoked permissions purge cached text).
