//Assignments whose left side is not a plain lval (#281). 5.03 turns the last term
//into its address: x+y=v stores 8 bytes at x+&y, and x++=v drops the increment.
I64 x=0,*b=CAlloc(256);
U8 *c=CAlloc(256);
x+x=2;
"x=%d\n",x;
b[0]=8;
b[0]+b[0]=5;
"b %d %d %d\n",b[0],b[1],b[8];
b[0]=1;
b[0]*b[0]=7;
"b %d %d\n",b[0],b[1];
b[0]=0;
"v %d\n",b[0]+b[0]=9;
"b %d\n",b[0];
c[0]=2;
c[0]+c[0]=0x4142434445464748;
"c %X %X\n",c(I64 *)[0],c(I64 *)[1];
x=10;
x++=3;
"x %d\n",x;
x=10;
"v %d ",x++=4;
"x %d\n",x;
x=10;
x--=3;
"x %d\n",x;
x=10;
++x=5;
"x %d\n",x;
x=10;
x++ +=3;
"x %d\n",x;
x=10;
x(I32)=1;
"x %d\n",x;

//The address of a pointer keeps its class: x is scaled by 8, also for U8 *.
class C3{U8 *q; I64 a[8];};
class C4{I64 *q; I64 a[8];};
C3 c3; C4 c4;
MemSet(&c3,0,sizeof(C3)); MemSet(&c4,0,sizeof(C4));
x=3;
x+c3.q=0x1122334455667788;
x+c4.q=0x1122334455667788;
"c3 %X %X %X %X\n",c3.q,c3.a[0],c3.a[1],c3.a[2];
"c4 %X %X %X %X\n",c4.q,c4.a[0],c4.a[1],c4.a[2];

U0 Loc()
{
  I64 i=0,j=4;
  i+i=6;
  j++=7;
  "i %d j %d\n",i,j;
}
Loc;

//&&, || and chained comparisons on the left store at their truth value, address 0
//or 1 (#287): compiled, never called.
U0 Chains(I64 a,I64 d,I64 e)
{
  a&&d=3;
  a||d=3;
  a<d<e=3;
}
"chains\n";
Free(b);
Free(c);
