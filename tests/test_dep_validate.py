"""Tests for depends_on validation, short-ID resolution, and cycle rejection."""

from __future__ import annotations

import sqlite3
import unittest

from teamd import db


def _setup_db() -> sqlite3.Connection:
    conn = db.connect(":memory:")
    db.init_db(conn)
    conn.execute(
        "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
        ("peers-bridge", "Peers Bridge", "acme/peers-bridge", 1),
    )
    conn.execute(
        """
        INSERT INTO areas (
            area_id, project_id, name, scope_globs, branch, base_commit,
            approved_by, approved_at, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        """,
        ("api", "peers-bridge", "api", "[]", "area/api", "abc123", "human", 1, 1),
    )
    return conn


class DependsOnValidationTests(unittest.TestCase):
    def test_rejects_missing_non_list_non_string_and_null_entries(self) -> None:
        conn = _setup_db()

        with self.assertRaises(ValueError) as ctx:
            db.create_task(
                conn,
                {
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "missing dep create",
                    "depends_on": ["T-DOES-NOT-EXIST"],
                },
            )
        self.assertIn("T-DOES-NOT-EXIST", str(ctx.exception))

        for bad_payload in ("T-A", 123, "", False, [123], [None]):
            with self.assertRaises(ValueError, msg=f"payload={bad_payload!r}"):
                db.create_task(
                    conn,
                    {
                        "project_id": "peers-bridge",
                        "area_id": "api",
                        "title": "bad type create",
                        "depends_on": bad_payload,
                    },
                )

        task = db.create_task(
            conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "base task",
            },
        )
        tid = task["task_id"]

        with self.assertRaises(ValueError) as ctx:
            db.update_task(conn, tid, {"depends_on": ["T-MISSING-UPDATE"]}, "human")
        self.assertIn("T-MISSING-UPDATE", str(ctx.exception))

        for bad_payload in (None, "T-A", 123, "", False, [123], [None]):
            with self.assertRaises(ValueError, msg=f"payload={bad_payload!r}"):
                db.update_task(conn, tid, {"depends_on": bad_payload}, "human")

    def test_resolves_unique_short_id_and_rejects_missing_wildcard_or_ambiguous(
        self,
    ) -> None:
        conn = _setup_db()
        target = db.create_task(
            conn,
            {
                "task_id": "T-01JABC000000000000866A",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "short id target",
            },
        )
        target_id = target["task_id"]
        second = db.create_task(
            conn,
            {
                "task_id": "T-01JABC000000000000999B",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "second target",
            },
        )
        second_id = second["task_id"]

        # Unique short ID with '#' resolves to canonical ID and deduplicates in order.
        created = db.create_task(
            conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "created with short id",
                "depends_on": ["#866A", second_id, target_id, "   "],
            },
        )
        self.assertEqual(created["depends_on"], [target_id, second_id])

        # Bare lowercase suffix resolves to canonical ID on update.
        other = db.create_task(
            conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "updated with short id",
            },
        )
        other_id = other["task_id"]
        updated = db.update_task(conn, other_id, {"depends_on": ["866a"]}, "human")
        self.assertEqual(updated["depends_on"], [target_id])

        # Nonexistent short IDs, lone '#', whitespace, and LIKE wildcards fail closed.
        for bad in ("#9999", "#", "##866A", "#86 6A", "%", "_", "\\", "#%", "#_"):
            with self.assertRaises(ValueError, msg=f"bad={bad!r}") as ctx:
                db.create_task(
                    conn,
                    {
                        "project_id": "peers-bridge",
                        "area_id": "api",
                        "title": "bad short id",
                        "depends_on": [bad],
                    },
                )
            self.assertIn(bad, str(ctx.exception))

        # Second task sharing ASCII case-insensitive suffix makes '#866a' ambiguous.
        db.create_task(
            conn,
            {
                "task_id": "T-01JXYZ000000000000866a",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "ambiguous twin",
            },
        )
        with self.assertRaises(ValueError) as ctx:
            db.create_task(
                conn,
                {
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "ambiguous create",
                    "depends_on": ["#866a"],
                },
            )
        self.assertIn("#866a", str(ctx.exception))
        self.assertIn("Ambiguous", str(ctx.exception))

        with self.assertRaises(ValueError) as ctx:
            db.update_task(conn, other_id, {"depends_on": ["#866a"]}, "human")
        self.assertIn("#866a", str(ctx.exception))
        self.assertIn("Ambiguous", str(ctx.exception))

    def test_rejects_self_two_node_and_three_node_cycles_and_tolerates_legacy_cycle(
        self,
    ) -> None:
        conn = _setup_db()

        # Self-dependency on create.
        with self.assertRaises(ValueError) as ctx:
            db.create_task(
                conn,
                {
                    "task_id": "T-SELF-CREATE",
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "self create",
                    "depends_on": ["T-SELF-CREATE"],
                },
            )
        self.assertIn("T-SELF-CREATE", str(ctx.exception))

        a = db.create_task(
            conn,
            {
                "task_id": "T-CYC-A",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "A",
            },
        )
        b = db.create_task(
            conn,
            {
                "task_id": "T-CYC-B",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "B",
                "depends_on": [a["task_id"]],
            },
        )
        c = db.create_task(
            conn,
            {
                "task_id": "T-CYC-C",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "C",
                "depends_on": [b["task_id"]],
            },
        )

        # Self-dependency on update.
        with self.assertRaises(ValueError) as ctx:
            db.update_task(conn, a["task_id"], {"depends_on": [a["task_id"]]}, "human")
        self.assertIn(a["task_id"], str(ctx.exception))

        # 2-node cycle on update: A -> B -> A.
        with self.assertRaises(ValueError) as ctx:
            db.update_task(conn, a["task_id"], {"depends_on": [b["task_id"]]}, "human")
        msg = str(ctx.exception)
        self.assertIn(a["task_id"], msg)
        self.assertIn(b["task_id"], msg)

        # 3-node cycle on update: A -> C -> B -> A.
        with self.assertRaises(ValueError) as ctx:
            db.update_task(conn, a["task_id"], {"depends_on": [c["task_id"]]}, "human")
        msg = str(ctx.exception)
        self.assertIn(a["task_id"], msg)
        self.assertIn(c["task_id"], msg)

        # 2-node cycle on create when a legacy row already points to the new task ID.
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at
            )
            VALUES ('T-LEGACY-PTR', 'peers-bridge', 'api', 'legacy ptr', '["T-NEW-CYC"]', 'queued', 'human', 1, 1)
            """
        )
        with self.assertRaises(ValueError) as ctx:
            db.create_task(
                conn,
                {
                    "task_id": "T-NEW-CYC",
                    "project_id": "peers-bridge",
                    "area_id": "api",
                    "title": "new cyc",
                    "depends_on": ["T-LEGACY-PTR"],
                },
            )
        msg = str(ctx.exception)
        self.assertIn("T-NEW-CYC", msg)
        self.assertIn("T-LEGACY-PTR", msg)

        # Unrelated legacy cycle in DB must not hang DFS traversal.
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at
            )
            VALUES
              ('T-ORPH-1', 'peers-bridge', 'api', 'orphan 1', '["T-ORPH-2"]', 'queued', 'human', 1, 1),
              ('T-ORPH-2', 'peers-bridge', 'api', 'orphan 2', '["T-ORPH-1"]', 'queued', 'human', 1, 1)
            """
        )
        resolved = db.validate_and_resolve_depends_on(conn, "T-FRESH", ["T-ORPH-1"])
        self.assertEqual(resolved, ["T-ORPH-1"])

    def test_scope_prevents_leaking_hidden_tasks_and_detects_hidden_cycles(
        self,
    ) -> None:
        conn = _setup_db()
        conn.execute(
            "INSERT INTO projects (project_id, name, repo, created_at) VALUES (?, ?, ?, ?)",
            ("secret-proj", "Secret", "acme/secret", 1),
        )
        conn.execute(
            """
            INSERT INTO areas (
                area_id, project_id, name, scope_globs, branch, base_commit,
                approved_by, approved_at, created_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            ("secret-api", "secret-proj", "api", "[]", "area/api", "abc123", "human", 1, 1),
        )

        allowed = {"peers-bridge"}
        bob_id = "PER-BOB"
        db.create_task(
            conn,
            {
                "task_id": "T-PUB-7777",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Public",
            },
        )
        db.create_task(
            conn,
            {
                "task_id": "T-SEC-7777",
                "project_id": "secret-proj",
                "area_id": "secret-api",
                "title": "SecretTitle",
            },
        )
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at,
                proposed_by_person_id, approved_at
            )
            VALUES
              ('T-PROP-ALICE', 'peers-bridge', 'api', 'Alice proposal', '[]', 'queued', 'alice', 1, 1, 'PER-ALICE', NULL),
              ('T-PROP-BOB', 'peers-bridge', 'api', 'Bob proposal', '[]', 'queued', 'bob', 1, 1, 'PER-BOB', NULL)
            """
        )

        # Hidden task error matches missing task error identically.
        with self.assertRaises(ValueError) as hidden_ctx:
            db.validate_and_resolve_depends_on(
                conn, "T-CALLER", ["T-SEC-7777"], allowed, bob_id
            )
        with self.assertRaises(ValueError) as missing_ctx:
            db.validate_and_resolve_depends_on(
                conn, "T-CALLER", ["T-NOPE-7777"], allowed, bob_id
            )
        self.assertEqual(
            str(hidden_ctx.exception).replace("T-SEC-7777", "X"),
            str(missing_ctx.exception).replace("T-NOPE-7777", "X"),
        )
        self.assertNotIn("SecretTitle", str(hidden_ctx.exception))

        # Unapproved proposal visibility: Bob sees own proposal, not Alice's.
        self.assertEqual(
            db.validate_and_resolve_depends_on(
                conn, "T-CALLER", ["T-PROP-BOB"], allowed, bob_id
            ),
            ["T-PROP-BOB"],
        )
        with self.assertRaises(ValueError):
            db.validate_and_resolve_depends_on(
                conn, "T-CALLER", ["T-PROP-ALICE"], allowed, bob_id
            )

        # Scoped short ID resolves uniquely without ambiguity leak.
        resolved = db.validate_and_resolve_depends_on(
            conn, "T-CALLER", ["#7777"], allowed, bob_id
        )
        self.assertEqual(resolved, ["T-PUB-7777"])

        # Cycle through a hidden task is rejected without leaking its ID.
        db.update_task(conn, "T-SEC-7777", {"depends_on": ["T-PUB-7777"]}, "human")
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at
            )
            VALUES ('T-PUB-BRIDGE', 'peers-bridge', 'api', 'bridge', '["T-SEC-7777"]', 'queued', 'human', 1, 1)
            """
        )
        with self.assertRaises(ValueError) as ctx:
            db.validate_and_resolve_depends_on(
                conn, "T-PUB-7777", ["T-PUB-BRIDGE"], allowed, bob_id
            )
        self.assertNotIn("T-SEC-7777", str(ctx.exception))

    def test_legacy_invalid_and_cyclic_rows_load_cleanly(self) -> None:
        conn = _setup_db()
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at
            )
            VALUES
              ('T-LEG-A', 'peers-bridge', 'api', 'legacy A', '["T-LEG-B", "#8666", "T-GHOST"]', 'queued', 'human', 1, 1),
              ('T-LEG-B', 'peers-bridge', 'api', 'legacy B', '["T-LEG-A"]', 'queued', 'human', 2, 2)
            """
        )

        got_a = db.get_task(conn, "T-LEG-A")
        assert got_a is not None
        self.assertEqual(got_a["depends_on"], ["T-LEG-B", "#8666", "T-GHOST"])

        got_b = db.get_task(conn, "T-LEG-B")
        assert got_b is not None
        self.assertEqual(got_b["depends_on"], ["T-LEG-A"])

        listed = db.list_tasks(conn, project_id="peers-bridge")
        listed_ids = {t["task_id"] for t in listed}
        self.assertIn("T-LEG-A", listed_ids)
        self.assertIn("T-LEG-B", listed_ids)

    def test_legacy_invalid_and_cycle_resend_and_prune_allowed_new_validated(
        self,
    ) -> None:
        conn = _setup_db()
        valid_dep = db.create_task(
            conn,
            {
                "task_id": "T-VALID-1234",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Valid dep",
            },
        )
        conn.execute(
            """
            INSERT INTO tasks (
                task_id, project_id, area_id, title, depends_on,
                status, created_by, created_at, updated_at
            )
            VALUES
              ('T-LEG-A', 'peers-bridge', 'api', 'legacy A', '["T-LEG-B", "#8666", "T-GHOST"]', 'queued', 'human', 1, 1),
              ('T-LEG-B', 'peers-bridge', 'api', 'legacy B', '["T-LEG-A"]', 'queued', 'human', 2, 2),
              ('T-CYC-NEW', 'peers-bridge', 'api', 'new cycle source', '["T-LEG-A"]', 'queued', 'human', 3, 3)
            """
        )

        # Resending unchanged legacy invalid + cyclic values succeeds.
        resaved = db.update_task(
            conn,
            "T-LEG-A",
            {"depends_on": ["T-LEG-B", "#8666", "T-GHOST"]},
            "human",
        )
        self.assertEqual(resaved["depends_on"], ["T-LEG-B", "#8666", "T-GHOST"])

        # Adding a valid new dependency while preserving legacy entries succeeds.
        with_new = db.update_task(
            conn,
            "T-LEG-A",
            {"depends_on": ["T-LEG-B", "#8666", "T-GHOST", "#1234"]},
            "human",
        )
        self.assertEqual(
            with_new["depends_on"], ["T-LEG-B", "#8666", "T-GHOST", valid_dep["task_id"]]
        )

        # Adding a newly invalid dependency still fails.
        with self.assertRaises(ValueError) as ctx:
            db.update_task(
                conn,
                "T-LEG-A",
                {"depends_on": ["T-LEG-B", "#8666", "T-NEW-BAD"]},
                "human",
            )
        self.assertIn("T-NEW-BAD", str(ctx.exception))

        # Adding a newly cyclic dependency still fails.
        with self.assertRaises(ValueError) as ctx:
            db.update_task(
                conn,
                "T-LEG-A",
                {"depends_on": ["T-LEG-B", "#8666", "T-CYC-NEW"]},
                "human",
            )
        self.assertIn("Cyclic", str(ctx.exception))

        # Removing legacy invalid values succeeds.
        pruned = db.update_task(
            conn,
            "T-LEG-A",
            {"depends_on": [valid_dep["task_id"]]},
            "human",
        )
        self.assertEqual(pruned["depends_on"], [valid_dep["task_id"]])

    def test_suffix_match_requires_at_least_four_characters(self) -> None:
        conn = _setup_db()
        db.create_task(
            conn,
            {
                "task_id": "T-01JABC000000000000866A",
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Suffix target",
            },
        )
        # 4 characters succeeds (with or without leading '#').
        ok1 = db.create_task(
            conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Four char with hash",
                "depends_on": ["#866A"],
            },
        )
        self.assertEqual(ok1["depends_on"], ["T-01JABC000000000000866A"])

        ok2 = db.create_task(
            conn,
            {
                "project_id": "peers-bridge",
                "area_id": "api",
                "title": "Four char bare",
                "depends_on": ["866a"],
            },
        )
        self.assertEqual(ok2["depends_on"], ["T-01JABC000000000000866A"])

        # Shorter than 4 characters fails closed even when unique.
        for short in ("#66A", "66A", "#6A", "A", "#a"):
            with self.assertRaises(ValueError, msg=f"short={short!r}") as ctx:
                db.create_task(
                    conn,
                    {
                        "project_id": "peers-bridge",
                        "area_id": "api",
                        "title": "Too short",
                        "depends_on": [short],
                    },
                )
            self.assertIn(short, str(ctx.exception))


if __name__ == "__main__":
    unittest.main()
