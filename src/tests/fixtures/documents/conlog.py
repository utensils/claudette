import socket, sys, threading, time
log = open(sys.argv[2], "a", buffering=1)
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(sys.argv[1]))); s.listen(64)
def handle(c):
    c.settimeout(2)
    try: data = c.recv(200)
    except Exception: data = b""
    log.write(f"{time.strftime('%H:%M:%S')} conn first={data[:60]!r}\n"); c.close()
while True:
    c, _ = s.accept(); threading.Thread(target=handle, args=(c,), daemon=True).start()
