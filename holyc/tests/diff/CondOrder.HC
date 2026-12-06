//Which operands of a condition run, shown by side effects.
I64 seen=0;
I64 T(I64 v)
{
  seen=seen*10+v;
  return v;
}
U0 Run()
{
  seen=0; if (T(0) && T(2)) "x"; "%d\n",seen;
  seen=0; if (T(1) || T(2)) "x"; "%d\n",seen;
  seen=0; if (T(1) && T(0) || T(3)) "x"; "%d\n",seen;
  seen=0; if (!(T(0) && T(2))) "x"; "%d\n",seen;
  seen=0; if (T(1)<T(0)<T(3)) "x"; "%d\n",seen;
  seen=0; if (T(1)<T(2)<T(3)) "x"; "%d\n",seen;
  seen=0; if (T(1)^^T(2)) "x"; "%d\n",seen;
  seen=0; while (T(1) && T(0)) "x"; "%d\n",seen;
  seen=0; if (T(0) & T(2)) "x"; "%d\n",seen;
  seen=0; if ((T(0) && T(2))+1) "x"; "%d\n",seen;
}
Run;
