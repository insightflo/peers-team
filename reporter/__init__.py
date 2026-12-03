"""peers-team device-local dgate watcher and idempotent outbox reporter."""

from .reporter import (
    DEFAULT_MAX_FILES,
    DEFAULT_OUTBOX_DIR,
    PERMANENT_REJECT_STATUSES,
    FileOutbox,
    OutboxFullError,
    ReporterClient,
    ReporterDaemon,
    backoff_sec,
    build_evidence_bundle,
    make_idempotency_key,
    read_dgate_fork,
    read_verdict_file,
    scan_verify_dir,
)

__version__ = "0.1.0"

__all__ = [
    "__version__",
    "DEFAULT_MAX_FILES",
    "DEFAULT_OUTBOX_DIR",
    "PERMANENT_REJECT_STATUSES",
    "FileOutbox",
    "OutboxFullError",
    "ReporterClient",
    "ReporterDaemon",
    "backoff_sec",
    "build_evidence_bundle",
    "make_idempotency_key",
    "read_dgate_fork",
    "read_verdict_file",
    "scan_verify_dir",
]
