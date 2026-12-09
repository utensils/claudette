import sys, threading, http.server, socketserver, json, os, tempfile
import gi
gi.require_version("Gtk", "3.0"); gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, WebKit2, GLib
hits=[]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self): hits.append(("GET",self.path)); self.send_response(200); self.end_headers(); self.wfile.write(b"ok")
    def do_POST(self): hits.append(("POST",self.path)); self.send_response(200); self.end_headers()
    def log_message(self,*a): pass
socketserver.TCPServer.allow_reuse_address=True
srv=socketserver.ThreadingTCPServer(("127.0.0.1",18765),H); srv.daemon_threads=True
threading.Thread(target=srv.serve_forever,daemon=True).start()
# Separate listener for preconnect: any TCP connection counts.
import socket
conns=[]
ls=socket.socket(); ls.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); ls.bind(("127.0.0.1",18767)); ls.listen(16)
def acc():
    while True:
        c,_=ls.accept(); conns.append(1); c.close()
threading.Thread(target=acc,daemon=True).start()
RULES='[{"trigger":{"url-filter":".*","resource-type":["ping"]},"action":{"type":"block"}}]'
CHILD = """<a id=c href='http://127.0.0.1:18765/nav-child' ping='http://127.0.0.1:18765/ping-child'>x</a>
<script>document.getElementById('c').addEventListener('click',e=>{});document.getElementById('c').click();</script>"""
HTML = f"""<!doctype html><html><head>
<link rel=preconnect href='http://127.0.0.1:18767/'>
<link rel=dns-prefetch href='http://127.0.0.1:18767/'>
</head><body>
<iframe srcdoc="{CHILD.replace('"','&quot;')}" sandbox="allow-scripts"></iframe>
<a id=a href='http://127.0.0.1:18765/nav' ping='http://127.0.0.1:18765/ping-main' target=_blank>x</a>
<script>
var l=document.createElement('link');l.rel='preconnect';l.href='http://127.0.0.1:18767/';document.head.appendChild(l);
setTimeout(()=>{{document.getElementById('a').click(); try{{navigator.sendBeacon('http://127.0.0.1:18765/beacon','x')}}catch(e){{}}}},300);
document.title = 'rtc=' + (typeof RTCPeerConnection);
</script></body></html>"""
mode=sys.argv[1]
win=Gtk.Window(); wv=WebKit2.WebView(); win.add(wv); win.show_all()
s=wv.get_settings()
print("enable-webrtc default:", s.get_enable_webrtc())
def load():
    wv.load_html(HTML, "http://127.0.0.1:18765/base")
def finish():
    print("title:", wv.get_title())
    print("hits:", sorted(set(p for _,p in hits)))
    print("preconnect tcp connections:", len(conns))
    Gtk.main_quit()
if mode=="filter":
    d=tempfile.mkdtemp()
    store=WebKit2.UserContentFilterStore.new(d)
    def saved(st,res):
        f=st.save_finish(res)
        wv.get_user_content_manager().add_filter(f)
        print("filter installed")
        load()
    store.save("claudette-doc-block-ping-v1", GLib.Bytes.new(RULES.encode()), None, saved)
else:
    load()
GLib.timeout_add(4000, finish)
Gtk.main()
