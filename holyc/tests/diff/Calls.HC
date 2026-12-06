//Argument order, defaults, gaps, lastclass, and who removes the arguments.
I64 order=0;
I64 Mark(I64 v)
{
  order=order*10+v;
  return v;
}
I64 Sum3(I64 a,I64 b,I64 c)
{
  return a*100+b*10+c;
}
"%d %d\n",Sum3(Mark(1),Mark(2),Mark(3)),order;
order=0;
I64 r=Sum3(Mark(1),Mark(2),Mark(3));
"%d %d\n",r,order;
I64 Dft(I64 a,I64 b=20,I64 c=30)
{
  return a+b+c;
}
"%d %d %d %d\n",Dft(1),Dft(1,2),Dft(1,,3),Dft(1,2,3);
I64 NoArgs()
{
  return 42;
}
I64 Dft1(I64 a=5)
{
  return a*2;
}
"%d %d %d %d\n",NoArgs,NoArgs()+1,Dft1,Dft1(7);
U0 ShowC(I64 v,U8 *cls=lastclass)
{
  "%d %s\n",v,cls;
}
I64 i64v=5;
U8 u8v=7;
U8 *str="s";
U0 ShowP(U8 *p,U8 *cls=lastclass)
{
  "%c %s\n",*p,cls;
}
ShowC(i64v);
ShowC(u8v);
ShowP(str);
ShowC(3);
I64 Base=1000;
I64 Late(I64 a=Base+1)
{
  return a;
}
Base=2000;
"%d\n",Late;
noargpop I64 Nap(I64 a,I64 b)
{
  return a-b;
}
I64 Var(...)
{
  no_warn argv;
  return argc;
}
I64 Probe()
{
  U8 *a,*b,*c,*d;
  a=GetRSP;
  Sum3(1,2,3);
  b=GetRSP;
  Nap(5,2);
  c=GetRSP;
  Var(1,2,3);
  d=GetRSP;
  return (b-a)*100+(c-b)*10+(d-c);
}
"%d %d %d\n",Probe,Nap(9,4),Var(1,2);
