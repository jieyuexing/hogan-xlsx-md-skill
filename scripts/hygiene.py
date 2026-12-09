"""Working tree and complete reachable-history publication guard."""
import collections
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

RULES = {
    'local-home-path': re.compile(rb'/[U]sers/|/home/[a-zA-Z0-9_-]+/|C:\\\\?[U]sers\\\\?'),
    'email': re.compile(rb'\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b'),
    'ticket-key': re.compile(rb'\b(?!(?:UTF-8|SHA-256|ISO-8601)\b)[A-Z]{2,12}-[0-9]{1,8}\b'),
    'company-domain': re.compile(
        rb'\b(?:[a-z0-9-]+\.)*(?:corp|company|employer|enterprise|intranet)(?:[.-][a-z0-9-]+)*\.(?:com|net|org|local|internal|test)\b',
        re.I,
    ),
}


def git(*args):
    return subprocess.check_output(['git', *args])


def clean_message(data):
    # Exempt only the email in a full, anchored attribution line; scan its name.
    pat = rb'^(Co-Authored-By:|Signed-off-by:) ([^\r\n<>]+) <([^<>\s]+)>\s*$'
    lines = []
    for line in data.splitlines():
        m = re.fullmatch(pat, line)
        if m and (m[3].startswith(b'noreply@') or m[3].endswith(b'@users.noreply.github.com')):
            line = m[1] + b' ' + m[2]
        lines.append(line)
    return b'\n'.join(lines)


def hits(data):
    return {k: len(p.findall(data)) for k, p in RULES.items() if p.search(data)}


def tree(commit):
    rows = []
    for row in git('ls-tree', '-rz', commit).split(b'\0'):
        if not row:
            continue
        meta, name = row.split(b'\t', 1)
        _mode, kind, oid = meta.split()
        if kind == b'blob':
            rows.append((oid.decode(), name))
    return rows


def history():
    if git('rev-parse', '--is-shallow-repository').strip() == b'true':
        raise SystemExit('hygiene: shallow history cannot satisfy publication gate')
    commits = git('rev-list', '--all').decode().splitlines()
    if not commits:
        raise SystemExit('hygiene: empty history')
    blobs = {}
    data_cache = {}
    findings = 0
    for c in commits:
        result = hits(clean_message(git('show', '-s', '--format=%B', c)))
        for k, n in result.items():
            print(f'{c}: message: {k}: {n}', file=sys.stderr)
            findings += n
        for oid, name in tree(c):
            blobs.setdefault(oid, set()).add(name)
            if oid not in data_cache:
                data_cache[oid] = git('cat-file', 'blob', oid)
            if b'\0' in data_cache[oid]:
                continue
            for k, n in hits(name).items():
                print(f'{c}: file-name: {k}: {n}', file=sys.stderr)
                findings += n
    skipped = 0
    for oid, names in blobs.items():
        data = data_cache[oid]
        if b'\0' in data:
            skipped += 1
            continue
        for k, n in hits(data).items():
            safe_names = ','.join(os.fsdecode(p) for p in sorted(names))
            print(f'{oid}: {safe_names}: {k}: {n}', file=sys.stderr)
            findings += n
    print(f'hygiene history: commits={len(commits)} blobs={len(blobs)} binary_skipped={skipped} blocking_hits={findings}')
    return int(bool(findings))


def scan(paths):
    failures = 0
    skipped = 0
    for name in paths:
        p = Path(name)
        try:
            data = os.fsencode(os.readlink(p)) if p.is_symlink() else p.read_bytes()
        except OSError:
            print('hygiene: unreadable tracked file', file=sys.stderr)
            failures += 1
            continue
        if b'\0' in data:
            skipped += 1
            continue
        for k, n in hits(os.fsencode(name)).items():
            print(f'hygiene: forbidden file name ({k})', file=sys.stderr)
            failures += n
        for k, pattern in RULES.items():
            for m in pattern.finditer(data):
                line = data[:m.start()].count(b'\n') + 1
                print(f'{name}:{line}: {k}', file=sys.stderr)
                failures += 1
    print(f'hygiene tree: files={len(paths)} binary_skipped={skipped} blocking_hits={failures}')
    return int(bool(failures))


def self_test():
    script = Path(__file__).with_suffix('.sh').resolve()
    samples = [
        ('local-home-path', b'/' + b'Users/synthetic/private'),
        ('email', b'synthetic' + b'@example.test'),
        ('ticket-key', b'SYNTH' + b'-12345'),
        ('company-domain', b'portal.' + b'employer' + b'.test'),
    ]
    with tempfile.TemporaryDirectory(prefix='hogan-hygiene-', dir=os.environ.get('TMPDIR')) as d:
        p = Path(d) / 'fixture.txt'
        def run(*args):
            return subprocess.run([str(script), *args], cwd=d, capture_output=True)
        for category, value in samples:
            p.write_bytes(value)
            r = run('--paths', p.name)
            assert r.returncode == 1 and category.encode() in r.stderr, (category, r.stderr)
        p.write_bytes(b'UTF-8 SHA-256 ISO-8601 synthetic public fixture\n')
        assert run('--paths', p.name).returncode == 0
        def localgit(*args):
            return subprocess.run(['git', *args], cwd=d, check=True, capture_output=True)
        localgit('init', '-q')
        localgit('config', 'user.name', 'Synthetic')
        localgit('config', 'user.email', 'fixture' + '@example.test')
        localgit('add', '.')
        localgit('commit', '-qm', 'fixture\n\nCo-Authored-By: Fixture <noreply' + '@example.test>')
        assert run('--history').returncode == 0
        p.write_bytes(samples[0][1])
        localgit('add', '.')
        localgit('commit', '-qm', 'bad path')
        assert run('--history').returncode == 1
        p.write_bytes(b'clean')
        localgit('add', '.')
        localgit('commit', '-qm', 'removed path')
        assert run('--history').returncode == 1
    print('hygiene self-test: four bad files rejected; generic identifiers and allowed trailer accepted; historical local path rejected after removal')
    return 0


def main():
    args = sys.argv[1:]
    if args == ['--self-test']:
        return self_test()
    if args and args[0] == '--paths' and len(args) > 1:
        return scan(args[1:])
    os.chdir(git('rev-parse', '--show-toplevel').decode().strip())
    if args == ['--history']:
        return history()
    if args:
        raise SystemExit('usage: scripts/hygiene.sh [--self-test | --history | --paths FILE ...]')
    paths = [os.fsdecode(p) for p in git('ls-files', '-z').split(b'\0') if p]
    if not paths:
        raise SystemExit('hygiene: no tracked files')
    return scan(paths)


if __name__ == '__main__':
    sys.exit(main())
