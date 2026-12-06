//Variadic functions: argc, argv and the arguments after the fixed ones.
I64 Cnt(...)
{
  no_warn argv;
  return argc;
}
I64 Add(I64 base,...)
{
  I64 i,s=base;
  for (i=0;i<argc;i++)
    s+=argv[i];
  return s;
}
I64 Last(...)
{
  return argv[argc-1];
}
"%d %d %d\n",Cnt,Cnt(),Cnt(1,2,3);
"%d %d %d\n",Add(100),Add(100,1,2,3),Last(4,5,6);
"%d %d %d %d %d\n",1,2,3,4,5;
"%s-%s\n","a","b";
