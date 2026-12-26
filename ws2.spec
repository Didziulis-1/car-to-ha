# Winsock 2 on the IHU (WS2.dll). Proven on the unit by SensusRemoteLogger: the unit is known to
# export every name here. Fed to the SDK import generator (tools/ihu-genimports.py) to build
# sdk/lib/ws2.lib + sdk/lib/libihu_ws2.a, which the Rust port links; src/sys/net.rs binds the
# ihu_x_* thunks. Types are deliberately plain (unsigned int, void*) - the generator only needs
# them to spot float arguments (there are none), so the structs live in Rust, not here.
@dll WS2.dll
int WSAStartup(unsigned short ver, void *data);
int WSAGetLastError(void);
unsigned int socket(int af, int type, int proto);
int connect(unsigned int s, const void *addr, int len);
int send(unsigned int s, const char *buf, int len, int flags);
int recv(unsigned int s, char *buf, int len, int flags);
int closesocket(unsigned int s);
int select(int n, void *rd, void *wr, void *ex, const void *tv);
int ioctlsocket(unsigned int s, long cmd, unsigned long *arg);
int getsockopt(unsigned int s, int level, int name, char *val, int *len);
void *gethostbyname(const char *name);
