#!/usr/bin/python3
import json, os, sys
import time as launch_clock
log = LOG_PATH
silent = SILENT_MODE
with open(f'{log}.pids/{launch_clock.monotonic_ns():020d}-{os.getpid()}.pid', 'x'): pass

def take_exit_request(message):
    if 'method' not in message or 'id' not in message:
        return False
    marker = log + '.exit-on'
    try:
        with open(marker) as source:
            mode = json.load(source)
    except FileNotFoundError:
        return False
    if message['method'] != mode['method']:
        return False
    if mode['count'] > 1:
        mode['count'] -= 1
        with open(marker, 'w') as destination:
            json.dump(mode, destination)
        return False
    os.remove(marker)
    return True


def send(value):
    data = json.dumps(dict(jsonrpc='2.0', **value)).encode()
    sys.stdout.buffer.write(('Content-Length: %d\r\n\r\n' % len(data)).encode() + data)
    sys.stdout.buffer.flush()

while True:
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line: sys.exit(0)
        if line == b'\r\n': break
        if line.lower().startswith(b'content-length:'): length = int(line.split(b':')[1])
    message = json.loads(sys.stdin.buffer.read(length))
    exiting = take_exit_request(message)
    with open(log, 'a') as out: out.write(json.dumps(message) + '\n')
    if exiting: os._exit(9)
    if silent: continue
    method = message.get('method')
    if method == 'initialize':
        print('fake stderr', file=sys.stderr, flush=True)
        send(dict(id=message['id'], result=dict(capabilities={})))
    if method == 'initialized':
        if os.path.exists(log + '.version'):
            with open(log + '.version') as source:
                send(dict(method='$/typescriptVersion', params=json.load(source)))
        send(dict(id='progress', method='window/workDoneProgress/create', params=dict(token='load')))
        send(dict(method='$/progress', params=dict(token='load', value=dict(kind='begin', title='Loading project', percentage=23))))
    if method in ('textDocument/didOpen', 'textDocument/didChange'):
        doc = message['params']['textDocument']
        diagnostic = dict(range=dict(start=dict(line=0, character=0), end=dict(line=0, character=1)), severity=1, message='real framed diagnostic')
        send(dict(method='textDocument/publishDiagnostics', params=dict(uri=doc['uri'], version=doc['version'], diagnostics=[diagnostic])))
    if method == 'textDocument/didSave':
        marker = log + '.crashed'
        if not os.path.exists(marker):
            open(marker,'w').close()
            sys.exit(1)
    if method == 'shutdown': send(dict(id=message['id'], result=None))
    if method == 'exit': sys.exit(0)
