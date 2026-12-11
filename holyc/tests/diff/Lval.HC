//Assignments whose left side is not a plain lval (#281). 5.03 turns the last term
//into its address: x+y=v stores 8 bytes at &y+x*sizeof(y) (x+&y for an index y),
//and x++=v drops the increment.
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

//So does the address of any variable, member, cast or *p after a single term: x is
//scaled by the size of the last term, while an index stays unscaled (#294). The
//store is always 8 bytes.
class C5{I64 a,b,c; U8 *q; I32 i,j; U8 u,v,pad[6]; F64 f,g;};
I64 One() {return 1;}
I64 *pp;
C5 c5,*p5=&c5;
I64 *q5=&c5;
U0 D5(U8 *s)
{
  I64 i;
  "%s",s;
  for (i=0;i<sizeof(C5)/8;i++)
    " %X",q5[i];
  "\n";
  MemSet(&c5,0,sizeof(C5));
}
D5("c5");
x=1;
x+c5.a=0x1122334455667788;
D5("a");
x+c5.i=0x1122334455667788;
D5("i");
x+c5.u=0x1122334455667788;
D5("u");
x+c5.f=0x1122334455667788;
D5("f");
x+p5->a=0x1122334455667788;
D5("->");
x+*q5=0x1122334455667788;
D5("*q");
x+q5[1]=0x1122334455667788;
D5("[]");
c5.a=1;
c5.a+c5.b=7;
D5("ab");
x+c5.i(I64)=0x1122334455667788;
D5("(I64)");
x+c5.u(I32)=0x1122334455667788;
D5("(I32)");
One+c5.i=0x1122334455667788;
D5("One");
//A compound left side is not scaled, even before a pointer.
x+x+c5.i=0x1122334455667788;
D5("x+x+i");
x+x+c5.q=0x1122334455667788;
D5("x+x+q");
//A pointer on the left scales y by its own size, and adds a pointer y as is.
pp=((&c5.c)(I64)-8*(&c5.i)(I64))(I64 *);
pp+c5.i=0x1122334455667788;
D5("pp+i");
pp=((&c5.a)(I64)-(&c5.q)(I64))(I64 *);
pp+c5.q=0x1122334455667788;
D5("pp+q");
//x-y for a U8 y stores at x-&y.
x=(&c5.c)(I64)+(&c5.u)(I64);
x-c5.u=0x1122334455667788;
D5("x-u");
//A pointer element of an index is added as is after a pointer; an I64 one is scaled.
class P6{U8 *a[2]; I64 d[2];};
P6 pz;
MemSet(&pz,0,sizeof(P6));
pp=0;
pp+pz.a[1]=0x1122334455667788;
pp=((&pz.d[1])(I64)-8*(&pz.d[0])(I64))(I64 *);
pp+pz.d[0]=0x5566;
"p6 %X %X %X %X\n",pz.a[0],pz.a[1],pz.d[0],pz.d[1];

U0 Loc()
{
  I64 i=0,j=4;
  C5 l;
  i+i=6;
  j++=7;
  "i %d j %d\n",i,j;
  MemSet(&l,0,sizeof(C5));
  l.a=2;
  l.a+l.a=9;
  "l %d %d %d\n",l.a,l.b,l.c;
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
