//Constructs the Adam sources use that the other programs do not.

//& of a value without an address is the value (Adam/Gr/SpriteSideBar.HC:50).
I64 x=5;
"%d %d %d\n",&7,&(x+3),Bt(&x,&2);

//A pointer to function pointers, as the kernel's ext[] (Adam/Win.HC:157).
I64 G1(I64 a) {return a;}
I64 G2(I64 a) {return a*10;}
I64 (**ep)(I64 a)=CAlloc(4*sizeof(U8 *));
ep[1]=&G1;
ep[2]=&G2;
"%d %d %d\n",ep[1]==&G1,(*ep[2])(3),ep[1](4);

//A cast of an assembler label reads what it labels (Adam/DevInfo.HC:213).
asm {
QLBL::	DU64	1234;
}
"%d\n",*QLBL(U64 *);

//A kernel variable on the right of an operator (Adam/Win.HC:262).
F64 old_ver=sys_os_version;
sys_os_version=5.25;
"%d %d %d\n",5.25==sys_os_version,5.0<sys_os_version,ToI64(10*sys_os_version)-ToI64(sys_os_version);
sys_os_version=old_ver;

//Explicit registers beside automatic ones (Adam/Gr/GrScrn.HC:168).
U0 RegMix()
{
  I64 reg RSI *dst=NULL,reg R13 c,row,col,
	num_rows=60,num_cols=80,i,j,cur_ch,
	reg R12 w1=640,w2=-7*w1+8,w3=7*w1,w4=0;
  c=3;
  for (row=0,i=0;row<2;row++)
    for (col=0;col<3;col++)
      i+=c+row;
  j=cur_ch=1;
  "%d %d %d %d %d %d %d %d %d %d\n",w1,num_rows,num_cols,c,w2,w3,w4,i,j,dst;
}
RegMix;

//Assembler that names the registers of reg variables (Adam/Gr/GrScrn.HC:233).
U0 RegAsm()
{
  I64 a=1,b=2,c=3,d=4,reg R13 x=10,reg R12 y=7;
  MOV	R13,R12
  ADD	R13,5
  "%d %d %d %d %d %d\n",a,b,c,d,x,y;
}
RegAsm;

//Assignments through a cast of a reg variable (Adam/Gr/GrScrn.HC:189-250).
U0 CastReg()
{
  U8 *buf=MAlloc(256);
  I64 reg RSI *dst=buf,reg R12 w=8,w2=-7+w,i;
  dst(U8 *)+=w;
  dst(U8 *)+=3;
  *dst(U8 *)++=7;
  dst(U8 *)+=w2;
  for (i=2;i--;)
    *dst(U8 *)++=0;
  dst(U8 *)=buf+100;
  "%d %d\n",dst(U8 *)-buf,buf[11];
  Free(buf);
}
CastReg;

//* of a class variable that is not a pointer (Apps/ToTheFront/TTFFire.HC:218).
class QHead
{
  QHead *next,*last;
  I64 v;
};
QHead qhead;
qhead.next=&qhead;
qhead.v=5;
QHead *qp=qhead.next;
"%d %d %d\n",qp==*qhead,qp==&qhead,qhead.v;
