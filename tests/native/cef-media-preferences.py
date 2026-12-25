import os,json,tempfile,subprocess,threading,queue,time,pathlib,sys
# Real bundled CEF, private headless profile; no desktop settings modified.
base=os.environ.get("DESEGNOS_CEF_WORKER",str(pathlib.Path(__file__).resolve().parents[2]/"target/debug/cef/desegnos-cef-worker"))
for initial in [True,False,None]:
 with tempfile.TemporaryDirectory(prefix='dm-',dir='/tmp') as root:
  p=pathlib.Path(root)
  script="""const mq=matchMedia('(prefers-reduced-motion: reduce)'); const dark=matchMedia('(prefers-color-scheme: dark)'); const report=()=>({reduce:mq.matches,dark:dark.matches,paint:getComputedStyle(document.body).backgroundColor});"""
  style='<style>body{background:rgb(165,31,229)}@media(prefers-reduced-motion:reduce){body{background:rgb(10,170,255)}}</style>'
  (p/'child.html').write_text('<!doctype html>'+style+'<body><script>'+script+"const send=()=>parent.postMessage({child:report()},'*');mq.addEventListener('change',send);dark.addEventListener('change',send);send()</script>")
  (p/'host.html').write_text('<!doctype html>'+style+'<body><script>'+script+"const send=obj=>window.ipc.postMessage(JSON.stringify(obj));const own=()=>send({main:report()});addEventListener('message',e=>send(e.data));mq.addEventListener('change',own);dark.addEventListener('change',own);own()</script><iframe src=\"desegnos-canvas://editor/child.html\"></iframe>")
  env=os.environ.copy()
  for k in ['DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET']:env.pop(k,None)
  env['TMPDIR']=root;env['LIBGL_ALWAYS_SOFTWARE']='1';env['DESEGNOS_CEF_SOFTWARE']='1'
  w=subprocess.Popen([base],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=None,env=env)
  q=queue.Queue()
  def drain():
   while b:=w.stdout.readline():
    h=json.loads(b);data=w.stdout.read(h['bytes']) if h.get('bytes') else None
    if h['event']!='paint':q.put((h,data))
  reader=threading.Thread(target=drain,daemon=True);reader.start()
  def send(d):w.stdin.write((json.dumps(d)+'\n').encode());w.stdin.flush()
  reports=[]
  def wait_value(expected,expected_dark=True):
   # Both first author JS execution and actual CSS media paint readback.
   got={};end=time.monotonic()+12
   while time.monotonic()<end:
    h,b=q.get(timeout=max(.1,end-time.monotonic()))
    if h['event']=='error':raise RuntimeError(h)
    if h['event']!='ipc' or not b:continue
    r=json.loads(b); reports.append(r)
    for k,v in r.items():
     if k in ['main','child']:
      assert v['reduce']==expected,(initial,k,v,expected)
      assert v['dark']==expected_dark,(initial,k,v)
      assert v['paint']==('rgb(10, 170, 255)' if expected else 'rgb(165, 31, 229)'),v
      got[k]=v
    if len(got)==2:return
   raise AssertionError(('missing',got))
  try:
   send(dict(cmd='init',root=root,csp="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-src desegnos-canvas://editor;",width=320,height=240,scale=1,dark=True,active=True,noFence=True,shm=False,reducedMotion=initial))
   send(dict(cmd='files',files={'/__editor_canvas__':{'file':'host.html','mime':'text/html'},'/child.html':{'file':'child.html','mime':'text/html'}}))
   send(dict(cmd='load',url='desegnos-canvas://editor/__editor_canvas__'))
   wait_value(bool(initial))
   send(dict(cmd='reduced_motion',reducedMotion=not bool(initial)))
   wait_value(not bool(initial))
   send(dict(cmd='reduced_motion',reducedMotion=bool(initial)))
   wait_value(bool(initial))
   send(dict(cmd='appearance',dark=False))
   wait_value(bool(initial),False)
   if not initial:
    send(dict(cmd='reduced_motion',reducedMotion=True))
    wait_value(True,False)
   send(dict(cmd='reduced_motion',reducedMotion=None))
   wait_value(False,False)
   print('PASS actual bundled CEF init/change main+iframe media',initial,reports,flush=True)
  finally:
   if w.poll() is None:
    send(dict(cmd='close'))
    try:w.wait(timeout=8)
    except subprocess.TimeoutExpired:w.kill();w.wait()
