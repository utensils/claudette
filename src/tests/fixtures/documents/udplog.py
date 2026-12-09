import socket, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", int(sys.argv[1])))
log = open(sys.argv[2], "a", buffering=1)
while True:
    data, addr = s.recvfrom(2048); log.write(f"UDP {len(data)} bytes from {addr}\n")
