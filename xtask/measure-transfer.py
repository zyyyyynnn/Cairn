import collections, http.server, os, subprocess, sys, threading, time, json
class Server(http.server.ThreadingHTTPServer):
    daemon_threads=True
    def handle_error(self,*args):
        if not isinstance(sys.exception(),ConnectionResetError):super().handle_error(*args)
    request_queue_size=64
class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version='HTTP/1.1'
    def log_message(self,*a): pass
    def do_GET(self):
        start=time.perf_counter()
        n=int(self.headers.get('content-length',0))
        data=self.rfile.read(n) if n else b''
        op=self.command+' '+('blob' if '/blobs/' in self.path else 'manifest')
        code=200 if self.command=='PUT' or self.path in objects else 404
        if self.command=='PUT': objects[self.path]=data
        pause=lag.get(op,0)
        if pause: time.sleep(pause/1000)
        body=b'' if code==200 or self.command=='HEAD' else b'<Error><Code>NoSuchKey</Code><Message>Missing</Message></Error>'
        if self.command=='GET' and code==200: body=objects[self.path]
        self.send_response(code)
        self.send_header('Content-Length',str(len(objects[self.path]) if code==200 and self.command=='HEAD' else len(body)))
        self.send_header('ETag','"sample"')
        self.end_headers()
        if body: self.wfile.write(body)
        logs[op].append((time.perf_counter()-start,n))
    do_PUT=do_HEAD=do_GET
objects={}
logs=collections.defaultdict(list)
lag={q:85 for q in ('GET manifest','HEAD blob','PUT blob','PUT manifest')}
s=Server(('127.0.0.1',0), Handler)
threading.Thread(target=s.serve_forever,daemon=True).start()
env={k:v for k,v in os.environ.items() if not k.startswith('FORGE_STORE_S3_')}
for k,v in dict(BUCKET='test-bucket',ENDPOINT='http://127.0.0.1:'+str(s.server_port),ACCESS_KEY_ID='loopback',SECRET_ACCESS_KEY='loopback',PATH_STYLE='true',READ_ONLY='false').items():
    env['FORGE_STORE_S3_'+k]=v
rc=subprocess.run(['pwsh','-NoProfile','-File','./scripts/xtask.ps1',*sys.argv[1:]],env=env).returncode
s.shutdown()
print('Loopback transfers',json.dumps({op:[len(ds),round(sum(t for t,n in ds),3),sum(n for t,n in ds)] for op,ds in logs.items()}))
sys.exit(rc or (not objects))
