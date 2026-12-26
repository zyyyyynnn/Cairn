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
        from urllib.parse import urlsplit, parse_qs
        loc=urlsplit(self.path)
        query=parse_qs(loc.query, keep_blank_values=True)
        code=200
        body=b''
        if self.command=='POST' and 'uploads' in query:
            body=b'<InitiateMultipartUploadResult><UploadId>run</UploadId></InitiateMultipartUploadResult>'
        elif self.command=='POST':
            import xml.etree.ElementTree as xml
            ids=[p.text for p in xml.fromstring(data).iter() if p.tag.endswith('PartNumber')]
            objects[loc.path]=b''.join(objects.pop((loc.path,num)) for num in ids)
            body=b'<CompleteMultipartUploadResult><ETag>"sample"</ETag></CompleteMultipartUploadResult>'
        elif self.command=='PUT':
            key=(loc.path,query['partNumber'][0]) if 'partNumber' in query else loc.path
            objects[key]=data
        elif loc.path in objects:
            if self.command=='GET': body=objects[loc.path]
        else:
            code=404
            if self.command=='GET': body=b'<Error><Code>NoSuchKey</Code><Message>Missing</Message></Error>'
        time.sleep(0.085)
        self.send_response(code)
        self.send_header('Content-Length',str(len(objects[loc.path]) if code==200 and self.command=='HEAD' else len(body)))
        self.send_header('ETag','"sample"')
        self.send_header("Last-Modified",self.date_time_string())
        self.end_headers()
        if body: self.wfile.write(body)
        logs[op].append((time.perf_counter()-start,n))
    do_POST=do_PUT=do_HEAD=do_GET
objects={}
logs=collections.defaultdict(list)
s=Server(('127.0.0.1',0), Handler)
threading.Thread(target=s.serve_forever,daemon=True).start()
env={k:v for k,v in os.environ.items() if not k.startswith('FORGE_STORE_S3_')}
for k,v in dict(BUCKET='test-bucket',ENDPOINT='http://127.0.0.1:'+str(s.server_port),ACCESS_KEY_ID='loopback',SECRET_ACCESS_KEY='loopback',PATH_STYLE='true',READ_ONLY='false').items():
    env['FORGE_STORE_S3_'+k]=v
rc=subprocess.run(['pwsh','-NoProfile','-File','./scripts/xtask.ps1',*sys.argv[1:]],env=env).returncode
s.shutdown()
print('Loopback transfers',json.dumps({op:[len(ds),round(sum(t for t,n in ds),3),sum(n for t,n in ds)] for op,ds in logs.items()}))
sys.exit(rc or (not objects))
