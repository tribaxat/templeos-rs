//Calls through function pointers, &Fun, and a pointer in a class.
I64 Twice(I64 a)
{
  return a*2;
}
I64 Thrice(I64 a)
{
  return a*3;
}
I64 (*fp)(I64 a)=&Twice;
"%d ",fp(5);
fp=&Thrice;
"%d\n",fp(5);
class COps
{
  I64 (*op)(I64 a);
  I64 k;
};
COps o;
o.op=&Twice;
o.k=7;
"%d\n",o.op(o.k);
I64 Apply(I64 (*f)(I64 a),I64 v)
{
  return f(v)+1;
}
"%d %d\n",Apply(&Twice,10),Apply(&Thrice,10);
I64 Sum(...)
{
  I64 i,s=0;
  for (i=0;i<argc;i++)
    s+=argv[i];
  return s;
}
I64 (*vp)(...)=&Sum;
"%d\n",vp(1,2,3,4);
