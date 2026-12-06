//A function defined again: code compiled before keeps calling the old one.
I64 F()
{
  return 1;
}
I64 CallF()
{
  return F;
}
extern I64 G();
I64 CallG()
{
  return G;
}
I64 G()
{
  return 10;
}
"%d %d\n",CallF,CallG;
I64 F()
{
  return 2;
}
I64 G()
{
  return 20;
}
"%d %d %d %d\n",CallF,CallG,F,G;
