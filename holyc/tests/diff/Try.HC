//try and catch: nested frames, passing an exception on, return inside try.
I64 Depth(I64 n)
{
  if (!n)
    throw('Deep');
  return Depth(n-1)+1;
}
U0 T1()
{
  try {
    "a ";
    Depth(5);
    "no ";
  } catch {
    "caught %c ",Fs->except_ch;
    Fs->catch_except=TRUE;
  }
  "after\n";
}
T1;
U0 Inner()
{
  try
    throw('In');
  catch
    "inner ";
}
U0 Outer()
{
  try {
    Inner;
    "no ";
  } catch {
    "outer %c ",Fs->except_ch;
    Fs->catch_except=TRUE;
  }
  "done\n";
}
Outer;
I64 Ret()
{
  try {
    "r ";
    return 5;
  } catch
    Fs->catch_except=TRUE;
  return 0;
}
"%d\n",Ret;
U0 Check()
{
  try
    throw('X');
  catch {
    "frames ok\n";
    Fs->catch_except=TRUE;
  }
}
Check;
I64 Loc()
{
  I64 v=7;
  try {
    v=8;
    throw('One');
  } catch {
    v+=10;
    Fs->catch_except=TRUE;
  }
  return v;
}
"%d\n",Loc;
try
  throw('Top');
catch {
  "top %c\n",Fs->except_ch;
  Fs->catch_except=TRUE;
}
U0 Nest()
{
  try {
    try
      throw('A');
    catch
      "in ";
  } catch {
    "out %c\n",Fs->except_ch;
    Fs->catch_except=TRUE;
  }
}
Nest;
