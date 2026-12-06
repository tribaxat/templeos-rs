//Recursion, mutual recursion through an extern, and a static local.
I64 Fib(I64 n)
{
  if (n<2)
    return n;
  return Fib(n-1)+Fib(n-2);
}
I64 Fact(I64 n)
{
  if (n<=1)
    return 1;
  return n*Fact(n-1);
}
"%d %d %d\n",Fib(20),Fact(20),Fact(1);
I64 Ack(I64 m,I64 n)
{
  if (!m)
    return n+1;
  if (!n)
    return Ack(m-1,1);
  return Ack(m-1,Ack(m,n-1));
}
"%d\n",Ack(2,3);
extern I64 IsOdd(I64 n);
I64 IsEven(I64 n)
{
  if (!n)
    return 1;
  return IsOdd(n-1);
}
I64 IsOdd(I64 n)
{
  if (!n)
    return 0;
  return IsEven(n-1);
}
"%d %d\n",IsEven(10),IsOdd(7);
I64 Counter()
{
  static I64 c=100;
  return c++;
}
"%d %d %d\n",Counter,Counter,Counter;
