import ctypes as C, sys, zlib, struct
X=C.CDLL("libX11.so.6"); X.XOpenDisplay.restype=C.c_void_p; X.XDefaultRootWindow.argtypes=[C.c_void_p]; X.XDefaultRootWindow.restype=C.c_ulong
class I(C.Structure): _fields_=[("w",C.c_int),("h",C.c_int),("xo",C.c_int),("fmt",C.c_int),("data",C.c_void_p),("bo",C.c_int),("bu",C.c_int),("bbo",C.c_int),("pad",C.c_int),("depth",C.c_int),("bpl",C.c_int),("bpp",C.c_int)]
X.XGetImage.argtypes=[C.c_void_p,C.c_ulong,C.c_int,C.c_int,C.c_uint,C.c_uint,C.c_ulong,C.c_int]; X.XGetImage.restype=C.POINTER(I)
d=X.XOpenDisplay(None); i=X.XGetImage(d,X.XDefaultRootWindow(d),0,0,1280,800,0xffffffff,2).contents
b=C.string_at(i.data,i.bpl*i.h); rows=[]
for y in range(i.h):
    r=b[y*i.bpl:y*i.bpl+i.w*4]; o=bytearray(i.w*3); o[0::3]=r[2::4]; o[1::3]=r[1::4]; o[2::3]=r[0::4]; rows.append(b"\0"+bytes(o))
ch=lambda t,x: struct.pack(">I",len(x))+t+x+struct.pack(">I",zlib.crc32(t+x))
open(sys.argv[1],"wb").write(b"\x89PNG\r\n\x1a\n"+ch(b"IHDR",struct.pack(">IIBBBBB",i.w,i.h,8,2,0,0,0))+ch(b"IDAT",zlib.compress(b"".join(rows),6))+ch(b"IEND",b""))
