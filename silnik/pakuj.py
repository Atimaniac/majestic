"""Zbiera potrzebne pliki silnika: python pakuj.py <Build/release Ladybirda> <folder silnik obok Majestic.exe> <llvm-readobj>"""
import re, shutil, subprocess, sys
from pathlib import Path
src, dst, tool = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
EXE = ['majestic-silnik'] + ['ladybird-' + n for n in 'hub gpu net render image media video audio camera webrtc'.split()]
have = {p.name.lower(): p for p in (src / 'bin').iterdir() if p.is_file()}
todo, done = [e + '.exe' for e in EXE], set()
while todo:
    n = todo.pop().lower()
    if n in done or n not in have: continue
    done.add(n)
    out = subprocess.run([tool, '--coff-imports', str(have[n])], capture_output=True, text=True, errors='replace').stdout
    todo += re.findall(r'^\s*Name: (\S+\.dll)\s*$', out, re.M | re.I)
(dst / 'bin').mkdir(parents=True, exist_ok=True)
for n in done: shutil.copy2(have[n], dst / 'bin' / have[n].name)
shutil.copytree(src / 'share' / 'Lagom', dst / 'share' / 'Lagom', dirs_exist_ok=True)
shutil.copy2(src / 'LICENSES.txt', dst / 'LICENCJE.txt')
print(len(done), 'plików,', sum(p.stat().st_size for p in dst.rglob('*') if p.is_file()) >> 20, 'MB; brak:', [e for e in EXE if e + '.exe' not in done])
print('nieużyte dll:', sorted(n for n in have if n.endswith('.dll') and n not in done and not n.startswith('qt')))
