"""Składa ZIP wersji portable: python portable.py <Majestic.exe> <folder silnik z pakuj.py> <folder Microsoft.VC143.CRT> <plik zip>"""
import hashlib, json, re, subprocess, sys, zipfile
from pathlib import Path
exe, engine, crt, out = map(Path, sys.argv[1:5])
repo = Path(__file__).resolve().parent.parent

def licences():
    """Treść licencji bibliotek Rust wbudowanych w Majestic.exe."""
    meta = json.loads(subprocess.run(['cargo', 'metadata', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc'], cwd=repo, capture_output=True, check=True).stdout)
    texts, users, missing = {}, {}, []
    for p in sorted(meta['packages'], key=lambda p: p['name']):
        if p['name'] == 'majestic': continue
        who = f"{p['name']} {p['version']} ({p['license'] or 'licencja w pliku'})"
        root = Path(p['manifest_path']).parent
        found = [f for f in root.rglob('*') if f.is_file() and re.match(r'(licen[cs]e|copying|notice|copyright|unlicense)', f.name, re.I) and f.suffix.lower() in ('', '.md', '.txt') or f.is_file() and f.parent.name == 'LICENSES']
        if not found: missing.append(f"{who} {p['repository'] or ''}; autorzy: {', '.join(p['authors']) or 'w repozytorium'}")
        for f in found:
            t = f.read_text('utf-8', 'replace').strip()
            k = hashlib.sha256(' '.join(t.split()).encode()).hexdigest()
            texts[k] = t
            users.setdefault(k, []).append(who)
    part = ['Majestic używa poniższych bibliotek. Interfejs powstał w Slint (https://slint.dev), na licencji Royalty-free.\n']
    for k, t in texts.items(): part.append('=' * 78 + '\n' + '\n'.join(sorted(set(users[k]))) + '\n' + '-' * 78 + '\n' + t + '\n')
    part.append('=' * 78 + '\nBiblioteki bez własnego pliku licencji (obowiązuje licencja w nawiasie):\n' + '\n'.join(missing) + '\n')
    return '\n'.join(part)

runtime = ['msvcp140.dll', 'msvcp140_atomic_wait.dll', 'vcruntime140.dll', 'vcruntime140_1.dll']
files = {'Majestic.exe': exe, 'README.md': repo / 'README.md'}
files |= {'silnik/' + f.relative_to(engine).as_posix(): f for f in engine.rglob('*') if f.is_file()}
files |= {'silnik/bin/' + n: crt / n for n in runtime}
files['silnik/LICENCJA-Ladybird.txt'] = repo / 'silnik/LICENCJA-Ladybird.txt'
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for n, f in sorted(files.items()): z.write(f, 'Majestic/' + n)
    z.writestr('Majestic/portable.txt', 'Dopóki ten plik leży obok Majestic.exe, dane są w folderze dane obok programu.\r\n')
    z.writestr('Majestic/LICENCJE-Majestic.txt', licences())
print(len(files) + 2, 'plików,', out.stat().st_size >> 20, 'MB, SHA-256', hashlib.sha256(out.read_bytes()).hexdigest())
