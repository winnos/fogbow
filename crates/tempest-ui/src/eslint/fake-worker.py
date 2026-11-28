import json
import os
from pathlib import Path
import sys
import time

root = Path.cwd()
with (root / 'eslint-pids').open('a') as log:
    print(os.getpid(), file=log)

for raw in sys.stdin:
    request = json.loads(raw)
    with (root / 'eslint-requests').open('a') as log:
        print(raw.rstrip(), file=log)
    operation = request['op']
    hold = root / f"hold-{operation}-{Path(request['file']).name}"
    while hold.exists() or (root / f'hold-{operation}').exists():
        time.sleep(0.01)

    diagnostics = []
    output = None
    text = request['text']
    ignored = 'eslint-ignore-file' in text
    if (root / 'invalid-config').exists():
        diagnostics.append(dict(severity='error', message='Invalid ESLint config', rule=None,
                                fatal=True, start=dict(line=0, column=0), end=dict(line=0, column=0)))
    elif operation == 'fix':
        output = text.replace(' == ', ' === ')
    elif not ignored:
        for line, content in enumerate(text.splitlines()):
            if 'unused' in content:
                start = content.index('unused')
                column = len(content[:start].encode('utf-16-le')) // 2
                diagnostics.append(dict(severity='warning', message='Unused variable',
                                        rule='no-unused-vars', fatal=False,
                                        start=dict(line=line, column=column),
                                        end=dict(line=line, column=column + len('unused'))))
    print(json.dumps(dict(id=request['id'], ready=True, output=output,
                          report=dict(ignored=ignored, diagnostics=diagnostics))), flush=True)
