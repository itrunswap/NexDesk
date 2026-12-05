import os
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import zipfile
from contextlib import closing
from pathlib import Path

import portable


def cli(script, *args, success=True):
    result = subprocess.run(
        (sys.executable, Path(__file__).with_name(script), *args),
        capture_output=True, text=True, timeout=20,
    )
    if (result.returncode == 0) != success:
        raise AssertionError(result.stderr or result.stdout or result.returncode)


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="nexdesk-release-test-")
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)

    def test_two_signed_releases_reject_tampering_and_roll_back(self):
        private = self.root / "private.pem"
        public = self.root / "public.pem"
        portable.openssl("genpkey", "-algorithm", "ED25519", "-out", private)
        portable.openssl("pkey", "-in", private, "-pubout", "-out", public)
        payload = self.root / "payload"
        root = self.root / "installed"
        payload.mkdir()
        for revision in (1, 2):
            (payload / "runner").write_text(f"release-{revision}", encoding="utf-8")
            bundle = self.root / f"release-{revision}.zip"
            cli(
                "portable.py", "package", payload, bundle, "--version", f"1.0.{revision}",
                "--target", portable.current_target(), "--entrypoint", "runner", "--protocol", "1",
                "--key", private,
            )
            cli("portable.py", "verify", bundle, "--key", public)
            cli("portable.py", "install", root, bundle, "--key", public)
        with closing(sqlite3.connect(root / "activation.sqlite3")) as db:
            current, previous = db.execute("SELECT current,previous FROM active").fetchone()
        (root / "versions" / current / "payload" / "runner").write_text("tampered!", encoding="utf-8")
        cli("portable.py", "launch", root, "--key", public, success=False)
        corrupt = self.root / "corrupt.zip"
        with zipfile.ZipFile(bundle) as original, zipfile.ZipFile(corrupt, "w") as modified:
            for name in original.namelist():
                modified.writestr(name, b"tampered!" if name == "payload/runner" else original.read(name))
        cli("portable.py", "install", root, corrupt, "--key", public, success=False)
        cli("portable.py", "rollback", root, "--key", public)
        restored = portable.installed(root.resolve(), previous, public)
        self.assertEqual(restored.read_text(encoding="utf-8"), "release-1")
        cli("portable.py", "rollback", root, "--key", public, success=False)

    def test_snapshot_and_restore_does_not_resurrect_revoked_devices(self):
        primary = self.root / "directory.sqlite"
        checkpoint = self.root / "snapshot.sqlite"
        before = self.root / "before.sqlite"
        with closing(sqlite3.connect(primary)) as running:
            running.executescript(
                """PRAGMA journal_mode=WAL;
                CREATE TABLE device (id TEXT PRIMARY KEY, registration_key TEXT, fingerprint TEXT, revoked INT);
                INSERT INTO device VALUES ('device1', 'registered-1', 'key-1', 0);
                """
            )
            cli("database.py", "backup", primary, checkpoint, "--kind", "directory")
            cli("database.py", "backup", primary, checkpoint, "--kind", "directory", success=False)
            running.execute("UPDATE device SET revoked=1")
            running.execute("INSERT INTO device VALUES ('device2', 'registered-2', 'key-2', 1)")
            running.execute("INSERT INTO device VALUES ('device3', 'registered-3', 'key-3', 0)")
            running.commit()
        cli("database.py", "restore", checkpoint, primary, "--kind", "directory", "--stopped", "--before", before)
        with closing(sqlite3.connect(primary)) as db:
            self.assertEqual(db.execute("SELECT id,revoked FROM device ORDER BY id").fetchall(), [
                ("device1", 1), ("device2", 1),
            ])
        with closing(sqlite3.connect(before)) as db:
            self.assertEqual(db.execute("SELECT count(*) FROM device").fetchone(), (3,))

    def test_desktop_restore_from_old_profile_clears_unattended_approvals(self):
        primary = self.root / "desktop.sqlite3"
        restored = self.root / "restored.sqlite3"
        with closing(sqlite3.connect(primary)) as db:
            db.executescript(
                """CREATE TABLE lan_recent (id TEXT);
                INSERT INTO lan_recent VALUES ('previous-connection');
                CREATE TABLE lan_listener (port INT);
                INSERT INTO lan_listener VALUES (53980);
                CREATE TABLE desktop_access_policy (unattended INT);
                INSERT INTO desktop_access_policy VALUES (1);
                CREATE TABLE trusted_controller (id TEXT);
                INSERT INTO trusted_controller VALUES ('old-approval');
                """
            )
        cli("database.py", "restore", primary, restored, "--kind", "desktop", "--stopped")
        self.assertTrue(os.path.isfile(restored))
        with closing(sqlite3.connect(restored)) as db:
            self.assertEqual(db.execute("SELECT port FROM lan_listener").fetchone(), (53980,))
            self.assertEqual(db.execute("SELECT unattended FROM desktop_access_policy").fetchone(), (0,))
            self.assertEqual(db.execute("SELECT count(*) FROM trusted_controller").fetchone(), (0,))


if __name__ == "__main__":
    unittest.main()
