//Member access with . and ->, nested classes, unions, base classes.
class CPt
{
  I64 x,y;
};
class CBox
{
  CPt lo,hi;
  U8 name[8];
  CBox *next;
};
class CChild:CPt
{
  I64 z;
};
class CU
{
  union {
    I64 i;
    U8 b[8];
  };
  I16 w;
};
CBox b,*bp=&b;
b.lo.x=1; b.lo.y=2; bp->hi.x=3; bp->hi.y=4;
"%d %d %d %d\n",b.lo.x,bp->lo.y,b.hi.x,bp->hi.y;
b.name[0]='a'; b.name[1]='b'; b.name[2]=0;
"%s\n",b.name;
b.next=bp;
"%d\n",b.next->next->hi.y;
CChild c;
c.x=5; c.y=7; c.z=6;
"%d %d %d %d\n",c.x,c.y,c.z,sizeof(CChild);
"%d %d %d\n",offset(CBox.hi.y),sizeof(CBox),sizeof(CU);
CU u;
u.i=0x0102030405060708;
u.w=-2;
"%d %d %d\n",u.b[0],u.b[7],u.w;
CPt pts[3],*pp=pts;
pp[1].x=11;
(pp+2)->y=22;
"%d %d %d\n",pts[1].x,pts[2].y,&pts[2]-pp;
U0 Move(CPt *p,I64 dx)
{
  p->x+=dx;
}
Move(&b.lo,10);
"%d\n",b.lo.x;
U8 *pu=&b.hi;
"%d\n",pu-bp(U8 *);
