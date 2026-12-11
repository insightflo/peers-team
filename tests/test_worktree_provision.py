import json
import os
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
PROVISION = ROOT / 'scripts/worktree-provision.sh'
TEARDOWN = ROOT / 'scripts/worktree-teardown.sh'

class WorktreeProvisionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = pathlib.Path(self.tmp.name)
        self.repo = self.base / 'repo'
        self.repo.mkdir()
        self.git('init', '-q')
        self.git('config', 'user.email', 'test@example.invalid')
        self.git('config', 'user.name', 'Test')
        (self.repo / 'tracked').write_text('tracked-main')
        self.git('add', 'tracked')
        self.git('commit', '-qm', 'base')
        self.wt = self.base / 'wt'
        self.git('worktree', 'add', '-q', '-b', 'test-wt', str(self.wt))
    def git(self, *args):
        return subprocess.run(['git', '-C', str(self.repo), *args], check=True, capture_output=True, text=True)
    def run_script(self, script, *args):
        return subprocess.run([str(script), *map(str, args)], text=True, capture_output=True)
    def provision(self, *args):
        return self.run_script(PROVISION, '--source', self.repo, '--target', self.wt, *args)
    def test_copy_negation_and_json(self):
        (self.repo/'.env').write_text('secret')
        (self.repo/'.env.example').write_text('example')
        (self.repo/'certs').mkdir(); (self.repo/'certs/dev.pem').write_text('cert')
        (self.repo/'.worktreeinclude').write_text('.env\n.env.example\ncerts/\n!.env.example\n')
        result = self.provision('--json')
        self.assertEqual(result.returncode, 0, result.stderr)
        data = json.loads(result.stdout)
        self.assertEqual(set(data), {'copied','skipped_tracked','skipped_symlink','skipped_missing','errors','setup_ran','setup_exit_code','dry_run'})
        self.assertEqual((self.wt/'.env').read_text(), 'secret')
        self.assertFalse((self.wt/'.env.example').exists())
        self.assertEqual((self.wt/'certs/dev.pem').read_text(), 'cert')
        self.assertFalse((self.wt/'.env').is_symlink())
    def test_tracked_wins(self):
        (self.repo/'.worktreeinclude').write_text('tracked\n')
        (self.repo/'tracked').write_text('override')
        result = self.provision('--json')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.wt/'tracked').read_text(), 'tracked-main')
    def test_source_symlink_skipped(self):
        outside = self.base/'outside'; outside.write_text('secret')
        (self.repo/'leak').symlink_to(outside)
        (self.repo/'.worktreeinclude').write_text('leak\n')
        d=json.loads(self.provision('--json').stdout)
        self.assertFalse((self.wt/'leak').exists())
        self.assertTrue(d['skipped_symlink'])
    def test_target_symlink_blocked(self):
        (self.repo/'victim').write_text('safe'); (self.repo/'.worktreeinclude').write_text('victim\n')
        outside=self.base/'outside'; outside.mkdir(); (outside/'victim').write_text('untouched')
        (self.wt/'victim').symlink_to(outside/'victim')
        self.provision('--json')
        self.assertEqual((outside/'victim').read_text(), 'untouched')
    def test_symlink_parent_blocked(self):
        (self.repo/'dir').mkdir(); (self.repo/'dir/file').write_text('safe'); (self.repo/'.worktreeinclude').write_text('dir/\n')
        outside=self.base/'outside'; outside.mkdir(); (self.wt/'dir').symlink_to(outside)
        self.provision('--json')
        self.assertFalse((outside/'file').exists())
    def test_owned_hooks_and_order(self):
        (self.repo/'.worktreeinclude').write_text('payload\n'); (self.repo/'payload').write_text('yes')
        hook=self.wt/'.peers-env-setup.sh'; hook.write_text('test -f payload && echo ran > setup-result\n')
        self.assertEqual(self.provision().returncode, 0)
        self.assertFalse((self.wt/'setup-result').exists())
        self.assertEqual(self.provision('--owned').returncode, 0)
        self.assertTrue((self.wt/'setup-result').exists())
    def test_dry_run(self):
        (self.repo/'.worktreeinclude').write_text('newfile\n'); (self.repo/'newfile').write_text('x')
        d=json.loads(self.provision('--dry-run','--json').stdout)
        self.assertTrue(d['copied']); self.assertFalse((self.wt/'newfile').exists())
    def test_teardown_owned_only(self):
        hook=self.wt/'.peers-env-teardown.sh'; hook.write_text('echo done > teardown-result\n')
        self.assertEqual(self.run_script(TEARDOWN,'--target',self.wt).returncode,0)
        self.assertFalse((self.wt/'teardown-result').exists())
        self.assertEqual(self.run_script(TEARDOWN,'--target',self.wt,'--owned').returncode,0)
        self.assertTrue((self.wt/'teardown-result').exists())

if __name__ == '__main__': unittest.main()
